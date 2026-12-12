# Integration: a desktop app

A desktop app reads squad's state and acts on it only through the `squad` CLI. It never writes squad's files: squad
guards them with `flock` and atomic renames ([ADR-0008](../adr/0008-state-is-files-with-flock.md)), and a second
writer would race the engine. The app may watch files for live changes; the last section names which.

This file is the only contract an app is built against. A change to a command listed here updates this file in the
same pull request. Every example below was produced by running the built binary against a scratch state folder, unless
a line says "not verified".

## Contents

1. [Conventions](#conventions)
2. [Discover the commands](#discover-the-commands)
3. [Read the state](#read-the-state): `status`, `snapshot`, `queue`, `needs-you`, `show`, `sources`, `doctor`
4. [The project queue: `squad queue move`](#the-project-queue-squad-queue-move)
5. [Cards](#cards)
6. [The lead](#the-lead): `start`, `stop`, `model`, `now`, `tell`, `inbox`
7. [Threads](#threads): `history`, `lead-live`, `post`, `read`, `unread`, `react`, `resolve`, `settle`, `snooze`, `schedule`
8. [Asks and decisions](#asks-and-decisions): `ask`, `answer`, `decide`, `ship`
9. [Projects and channels](#projects-and-channels): `rename`, `archive`, `unarchive`, group chats
10. [Talk to the chief](#talk-to-the-chief): `ask`, `send`, `history`, `status`, `goals`, `memory`, `wake`
11. [Review loop](#review-loop-squad-show-project-card---json)
12. [Update squad](#update-squad)
13. [Switches](#switches)
14. [Files an app may watch](#files-an-app-may-watch)
15. [Remote calls](#remote-calls): `devices`, `pair`, `remote`, `remote-serve`, the remote client
16. [Not in v1](#not-in-v1)

## Conventions

- **Where squad looks.** `SQUAD_ROOT=<folder>` names the folder that holds `.claude/squad/`; without it squad looks
  above the binary and the current directory, and exits 1 with `squad: no .claude/squad above this binary or the
  current directory; set SQUAD_ROOT`. Paths in this file are relative to `.claude/squad/` unless they start with
  `.claude/`.
- **Output.** A command that has a JSON form prints it on stdout. Most print one line; `status`, `queue --json`,
  `queue move --json`, `doctor` and `schedule` print indented JSON. Parse JSON, never match on whitespace. Times are
  UTC ISO strings, `2026-12-03T12:00:00Z`. A refusal is one line on stderr and nothing on stdout.
- **Exit codes.** 0 done. 1 refused or failed (stderr says why). 2 a usage error, for the commands that check their own
  arguments (listed per command; a bare `squad` with a command it does not know also exits 2). `tell` has a third
  code, 3. A command whose table below gives no code uses these.
- **Who is "the owner".** Squad decides by looking at the process: a call is the owner's unless an environment
  variable `CLAUDE_CODE_SESSION_ID`, `CLAUDECODE` or `CLAUDE_CODE_ENTRYPOINT` is set, or an ancestor process is
  `claude`. Then the actor is an agent (`desktop`, `lead-<p>`, `worker-<key>`). These commands refuse an agent with
  exit 1 (`decide` allows an agent only a few cases): `decide`, `snooze`, `rename`, `archive`, `unarchive`, opening a channel or changing its responder, `chief ask`, `chief send`, `chief goals <text>`, `chief memory --forget|--forget-id|--clear`, `devices add`, `devices rm`, `pair` and `card rm`; `card edit` and
  `card archive` too while the card's worker record can still move; `chief wake` except as the watch's own heartbeat; and
  `update` except `update --check` with the default source. The app must start `squad` without those variables, and
  not from inside a Claude Code process.
  This check is best effort: it reads process ancestry and Claude Code's environment variables, so a process that
  detaches itself and clears those variables passes as the owner. It guards against mistakes, not against a hostile
  local process, and there is no token system.
- **Retries.** `tell` and `decide` accept `--request-id <key>` (1 to 128 of `A-Z a-z 0-9 . _ -`, starting with a
  letter or digit). The same id with the same arguments returns the first answer and does nothing twice; the same id
  with other arguments exits 1 (`request id <key> was used for other arguments`). The record is
  `requests/<command>-<key>.json`.
- **Reads that refresh files.** `squad status <project>` rewrites `<project>/state.json` (see the watch table), but only when
  something besides its `updated` time changed, so `updated` can be older than the last call. An app must not re-run
  `status` because `state.json` changed.
- **The clock.** `SQUAD_NOW` fixes squad's clock; it is for tests, an app does not set it.

## Discover the commands

`squad commands --json` prints a JSON list (the flag may be left out: the output is JSON either way). Each entry is
`{"name": str, "description": str, "argument_hint": str, "source": str}`. `source` is `project` or `user` for a
slash command from a skill or command folder, and `squad` for squad's own commands an app may call, in the order of
`crates/squad-cli/src/catalog.rs`. Exit 0. Example entry:
`{"name": "queue move", "description": "Move a card in a project's queue", "argument_hint": "<project> <key> --top|--before <key>|--after <key> [--json]", "source": "squad"}`.

## Read the state

### `squad status [--json]`

Every lead, the machine's worker slots and every project's inbox. Exit 0 (an empty state folder is an empty list), or 1
with `squad: status: <why>` when the state folder cannot be read. Text:

```
workers: 0 of 6 on this machine, 6 free
app: 0 of 3 workers, lead gone
```

`--json` prints one object:

| field | type | meaning |
|---|---|---|
| `version` | int | 1 |
| `generated_at` | str | the time of this read |
| `machine` | `{used, max, free}` ints | worker slots on this Mac |
| `leads` | list | one row per project that has a `SQUAD.md`, see below |
| `inbox` | list | the owner's open threads: `{project, thread, card (bool), why, unread (int), last, ask}` |

`why` is `block`, `mention` or `decision`; `last` and `ask` are `{n, ts, actor, type, text}` (text cut at 200
characters; `ask` has the whole text). A lead row:

```json
{"project": "app", "session": "abc12345", "kind": "background", "alive": false, "since": null, "asleep": false,
 "watchdog": false, "workers_running": 0, "waiting_on_owner": 0, "lead_md": null, "listening": false,
 "persistent": false, "channel": "project", "name": null, "coordinator": null, "unread": 0,
 "model": null, "effort": null, "runner": null}
```

`session` and `kind` (`background` or `interactive`) are null when the project has no lead; `alive` is a bool, or
null when there is no lead; `since` an ISO time or null; `asleep` true while the lead sleeps (a `tell` or a message
wakes it); `watchdog` true while a `squad watch --loop` runs for the project; `listening` true while the lead waits
on `squad wait`; `channel` is `project` or `free` and `name` the channel's name or null; `coordinator` a session id
or null; `unread` counts the owner's unread thread events; `model`, `effort` and `runner` come from `model.json`
(null when default). `now` (`{text, at}`) is added only while the lead has a line (see `squad now`).

### `squad status <project> [--json]`

One project. An unknown project is not an error: it prints an empty free channel and exits 0, writing nothing, so
check the name against `squad status --json` `leads[].project` first. Text for a project without a lead and workers:

```
lead: none
no workers
```

`--json` prints this object (the same object is stored in `<project>/state.json`):

```json
{"project": "app", "updated": "2026-12-03T12:00:00Z",
 "lead": {"session": "abc12345", "kind": "background", "pid": null, "status": null, "alive": false, "login": false,
          "since": null, "waiting": null, "asleep": false},
 "workers": [{"key": "high-one", "repo": "app", "status": "waits_owner", "session": null, "task_id": "t-1",
              "mr_url": "https://github.com/team/app/pull/7", "risk": "low", "reason": null, "proof": null,
              "title": "High one", "started": null, "last_progress": null, "queue_id": "app:mr-7", "step": null,
              "finished": null, "batch": null, "queued_at": "2026-12-03T11:00:00Z", "thread": "high-one",
              "outcome": "complete", "lease_until": null}],
 "waiting_on_owner": 1, "batch": null, "batches": [],
 "channel": {"kind": "project", "repos": ["app"], "name": null},
 "threads": [{"id": "high-one", "card": true, "from": null, "title": "High one", "created": "2026-12-03T12:00:00Z",
              "updated": "2026-12-03T12:00:00Z", "events": 3, "unread": 3, "resolved": false, "link": null,
              "read_by": {"worker-high-one": 3},
              "last": {"n": 3, "ts": "2026-12-03T12:00:00Z", "actor": "worker-high-one", "type": "summary", "text": ""}}],
 "coordinator": null, "typing": [], "schedules": []}
```

- `lead` is null without a lead; `now` is added inside it while a line exists. `pid`, `status`, `since`, `waiting`
  are null when the agent list gave no answer. On a server that is reached over ssh, null `pid`, `status`, `alive`,
  `login` and `since` mean the server could not list the lead sessions (the `claude` program was not on the PATH of the
  call); `spec.path` in the server's machine.yaml fixes it, see [Remote calls](#remote-calls).
- `workers[]` has one row per card. Strings or null unless noted: `key`, `repo`, `status` (values seen in the code:
  `queued`, `running`, `stopping`, `stopped`, `waits_owner`, `needs_owner`, `done`, `failed`, `unmet`, `verified`,
  `cancelled`, `stalled`, `interrupted`, and `orphaned` for a card with no record; not verified as complete, see
  [engine.md](../engine.md)), `session`, `task_id` (the run id
  `squad ship` takes), `mr_url`, `risk`, `reason`, `proof`, `title`, `started`, `last_progress`, `queue_id` (the id
  `squad decide` takes), `step`, `finished`, `batch`, `queued_at`, `thread`, `outcome`, `lease_until`; a finished row
  may add `outcome_label`. `orphaned` means the card file has no worker record.
- `threads[]` is the project's thread heads, newest `updated` first, at most 200: `card` says the thread is a card's
  journal (`from` then names the card it continues, else null); `unread` is the owner's unread event count;
  `read_by` maps each actor to the last event number it read; `link` is the first link an event carried or null.
- `batch` (the open batch) is null or an object, `batches` the last five finished ones `{id, finished, summary}`,
  `typing` a list, `coordinator` the one-off coordinator record or null: their shapes are not verified.
- `schedules` is the list `squad schedule <project> list` prints.
- `docs/engine.md` still describes an older `status` shape ("no `lead`, `threads`"); this file follows the binary.

`squad status <project> --idle` prints nothing and exits 1 while a worker runs, else 0 (the lead's helper; an app
reads `workers[].status` instead). Exit 1 with `usage: bin/squad status <project> ...` for a name that is not a slug.

### `squad snapshot --json`

See [Snapshot: the first paint](#snapshot-the-first-paint).

`squad snapshot --json` also puts `"lead_thread": "<id>"` (or `null`) on each project row: the lead chat
`squad lead-chat` would name, read only (no recorded case pins the snapshot).

### `squad lead-chat <project> [--json]`

The project's one lead chat: a thread the owner and the lead talk in. The file `<project>/lead-thread` (plain text, one
thread id) names it, and this command is the only thing that writes it: the first call adopts the project's oldest
unresolved thread that is not a card's (sorted by `created`, then id), or else picks the id `lead`; the file is all it
creates (the thread's own journal appears with its first event). Later calls only read. Text prints the id; `--json`
prints `{"project": "app", "thread": "lead", "created": true}` (`created` is false when the file already existed).
The owner and an agent may call it; it is on the remote allow-list. Exit 1 for an unknown project, 2 for bad arguments.

- `squad tell` also appends a `message` event with `"tell": "<inbox file name>"` (actor the caller, text the line) to the
  lead chat, but only when `<project>/lead-thread` exists; its output is unchanged, and without the file it works as before.
- A lead or coordinator may not resolve the lead chat (`squad: resolve: the lead chat stays open`, exit 1); the owner may.
  `post <p> -` from a lead refuses with a FIX line that names the lead chat id (or says to run `squad lead-chat <p>`).
- Any thread named in the file is a known thread, so `post`, `history` and `ask --thread` accept it before its first event.

### `squad queue [--json]`: the owner's decision queue

The things waiting for the owner across all projects: merge requests to approve, reviews, rule proposals, stuck cards,
questions, stopped cards. It is not a project's card queue (that is `queue.json`, see `queue move`). It asks the
forge for each merge request, so it can take a few seconds. Exit 0. Text, as recorded in `tests/py/owner.json`:

```
Waiting for you: 3
1. [high] app:mr-7 merge, 1d: app: 2 MRs, merge from !7  https://gitlab.com/me/app/-/merge_requests/7
2. [medium] app:mr-12 review, 1d: Big refactor  https://github.com/acme/app/pull/12
3. [rule] app:proposal-2026-12-02-tidy rule_change, 1d: Tidy the docs
```

An empty queue prints `Nothing waits for you.`. `--json` prints `{"version": 1, "generated_at": str, "items": [item]}`.
An item (the first one of the recorded fixture, shortened):

```json
{"id": "app:mr-7", "project": "app", "kind": "merge", "title": "app: 2 MRs, merge from !7",
 "detail": "held: risk high: touches auth\n!7 Auth fix (high risk)", "risk": "high",
 "created_at": "2026-12-02T10:00:00Z", "review_round": 1, "review_max": 3,
 "source": {"type": "mr", "url": "https://gitlab.com/me/app/-/merge_requests/7", "session_id": null, "task_id": "2026-12-01-app-1"},
 "diff": null, "actions": ["approve", "reject", "rework", "defer"],
 "mr": {"number": 7, "url": "https://gitlab.com/me/app/-/merge_requests/7", "title": "Auth fix",
        "source_branch": "fix-auth", "target_branch": "main", "author": "me", "created_at": "2026-12-02T09:00:00Z"},
 "ci": {"status": "success", "url": "https://gitlab.com/me/app/-/pipelines/1"},
 "rework": null, "chain": ["mr objects, as above"], "priority": 0}
```

`id` is what `squad decide` takes. `kind` is `merge`, `review`, `rule_change`, `stuck`, `question` or `stopped`.
`actions` lists the verbs `decide` accepts for it. `mr`, `ci`, `rework` and `chain` appear on merge and review items
only; `rework` is null or `{status: "running"|"ended", verdict, why}`; `diff` is a string or null; `risk` a string or
null; `ci` is null when the forge gave none. A rule proposal has `label` instead of `mr`. `priority` is an int,
lower first.

### `squad needs-you [--json]`: the ask feed

The questions leads asked the owner (`squad ask`), plus cards blocked in the queue and threads that ask the owner.
Exit 0. Text:

```
app
  q1 2026-12-03T12:00:00Z low-one: Ship the low one?
    options: yes | no (default: yes)
    https://example.com/x
```

An empty feed prints `needs-you: nothing open`. `--json` prints a list of `{"project": str, "items": [ask]}`, one per
project that has an open ask (`[]` when none). An ask:

```json
{"id": "q1", "ts": "2026-12-03T12:00:00Z", "project": "app", "card": "low-one", "session": "",
 "question": "Ship the low one?", "options": ["yes", "no"], "default": "yes", "link": "https://example.com/x",
 "status": "open"}
```

`id` is `q<n>` for a lead's ask, `queue:<project>/<key>` for a card the queue holds back, and `thread:<project>/<thread>`
for a thread that asks the owner; `squad answer` takes any of them. `card`, `session`, `default` and `link` are empty
strings when not set; `options` is a list of strings. `status` is `open` in this list; an answered ask leaves it.
Watched file: `needs-you.jsonl`, see the watch table.

### `squad show <project> --json`

Prints the project's config (`squad.yaml`, defaults filled in) on one line and exits 0; the flag is required (exit 2
with `usage: squad show <project> --json` without it). With a card key it is the review loop's read, see
[Review loop](#review-loop-squad-show-project-card---json). Example for a project without a worker command:

```json
{"worker": {"command": [], "resume": ["--resume", "{session}"]},
 "watch": {"passSeconds": 300, "quietAskSeconds": 900, "quietStopSeconds": 1800, "sleepMinSeconds": 60, "passCommand": []},
 "sources": [{"name": "cards", "kind": "cards", "into": "owner"}]}
```

`review` (`{"loop": bool, "maxRounds": int}`) appears only when it differs from the default (loop off, 2 rounds), for
example `"review": {"loop": true, "maxRounds": 3}` after `spec.review` is set and applied. An unknown project prints
the same defaults and exits 0; a `squad.yaml` that does not parse exits 1 with
`<file>:<line>: <why>` on stderr. Other fields of the config are not verified here.

### `squad sources <project> --json`

Where a project's cards come from (its `sources:`), with the state of the last pass. The flag is required (exit 2
otherwise). One line:

```json
{"version": 1, "project": "app", "sources": [{"name": "cards", "kind": "cards", "ok": null, "last_pass": null,
  "next_pass": null, "new_drafts": 0, "open_drafts": 0, "secrets": [], "error": null}]}
```

`ok` is a bool or null (never passed), `last_pass` and `next_pass` ISO times or null, `new_drafts` and `open_drafts`
ints, `secrets` a list of strings, `error` a string or null. An unknown project gives the default `cards` source and
exit 0. Row types other than `cards` are not verified.

### `squad doctor [--json]`

Checks the machine file and the installed jobs. Exit 0 when every row is ok, 1 when one fails, 2 on another
argument. Text, one line per row: `ok <name> <when>: <what>` or `FAIL <name>: <what>; <fix>`. `--json` prints an indented
list of `{"name": str, "when": str, "status": "ok"|"fail", "what": str, "fix": str|null}`. Run on a machine with no
`machine.yaml`:

```json
[{"name": "<home>/.config/squad/machine.yaml", "when": "", "status": "fail", "what": "does not exist",
  "fix": "run `squad setup`"}]
```

(exit 1). A row for an installed job (`status: "ok"`, `when` like `every 10m`, `what` like `last run <time>`) is from
`crates/squad-cli/tests/doctor.rs`, not run here: not verified.

## Snapshot: the first paint

`squad snapshot --json` (the flag is required; there is no text form, and without it the command exits 2). It only
reads, apart from the caches `squad status` itself refreshes. One JSON object:

```json
{
  "version": 1,
  "generated_at": "2026-12-03T12:00:00Z",
  "machine": {"used": 0, "max": 4, "free": 4},
  "leads": [{"project": "app", "session": "...", "alive": true, "asleep": false, "now": {"text": "reading the queue", "at": "..."},
             "model": "opus", "effort": "high", "runner": null, "unread": 0, "waiting_on_owner": 0, "...": "as squad status --json"}],
  "inbox": ["as squad status --json"],
  "asks": ["as squad needs-you --json"],
  "projects": [{
    "project": "app",
    "status": {"...": "as squad status app --json"},
    "cards": [{"key": "low", "path": "app/cards/low.md", "fields": {"title": "Low one", "effort": "low", "jira": "APP-7"}},
              {"key": "big", "path": "app/cards/big.md", "fields": {"title": "Big one"}, "long": ["tests"]}],
    "queue": [{"project": "app", "key": "high", "priority": 5, "queued_at": "...", "blocker": {"kind": "", "text": ""}, "position": 1}]
  }]
}
```

- `projects` holds every initialized project folder (a `SQUAD.md` or `squad.yaml`), by name.
- `cards` are the live cards only, without their bodies. A field longer than 300 characters (never `title`) is left out of `fields`
  and its name is in the card's `long` list (`long` is there only when a field was left out). Read one card whole
  with `squad card show`.
- There is no `projects[].threads`: the thread heads are `projects[].status.threads`, the same list `squad status <p>
  --json` prints.
- `queue` is in the order the tick starts cards; `position` counts from 1. A key missing from `now` means no line.
- Exit 0, or 1 when the state folder cannot be read.

After the first paint, the app follows file changes under `.claude/squad/` (paths per command in this file) and
re-runs `squad snapshot --json` when it needs a full refresh.

## The project queue: `squad queue move`

```
squad queue move <project> <key> --top [--json]
squad queue move <project> <key> --before <key> [--json]
squad queue move <project> <key> --after <key> [--json]
```

Moves one queued card in the project's queue; the tick starts cards in the queue's order (the owner's moved order,
then priority, then `queued_at`). Exactly one of `--top`, `--before`, `--after` is given.

- Text output: `moved <key> to <n> of <total>`.
- `--json` output (indented): the project's whole queue in its new order.

```json
{"version": 1, "project": "app",
 "items": [{"project": "app", "key": "low-one", "priority": 1, "queued_at": "2026-12-03T10:00:00Z",
            "blocker": {"kind": "new", "text": ""}, "rank": 0, "position": 1},
           {"project": "app", "key": "high-one", "priority": 5, "queued_at": "2026-12-03T11:00:00Z",
            "blocker": {"kind": "new", "text": ""}, "rank": 1, "position": 2}]}
```

  `position` counts from 1; `rank` is the stored order (from 0). `blocker.kind` is the queue entry's state
  (`new` in the example; the code also uses `waits_owner`, `week`, `limit` and `login`; not verified as complete) and
  `blocker.text` says why it waits. A card held by the plan's usage limit has kind `limit` and text `the usage limit
  holds it until <time>`; every other queued card of that project waits with kind `limit` and text `the usage limit
  <key> met holds <project> until <time>`.
- Exit codes: 0 moved; 1 refused, one stderr line `squad: queue move: <why>` and the file untouched: `unknown project
  <p>`, `<key> is not in <p>'s queue` (also for a `--before`/`--after` key), `<key> cannot move next to itself`;
  2 a usage error (none or several of the three flags, a missing key), stderr
  `usage: squad queue move <project> <key> --top | --before <key> | --after <key> [--json]`.
- Write: `<project>/queue.json` (a JSON array, replaced by rename) under the project's run lock.
- Live change: watch `<project>/queue.json`. A project's queue has no read command of its own: take it from
  `squad snapshot --json` (`projects[].queue`) or from the output of a move.

## Cards

A card is `<project>/cards/<key>.md`: a front matter block (`key: value` lines between two `---` lines), then a
Markdown body. An archived card is `<project>/cards/archive/<key>.md`; no queue or card listing reads that folder.

Card fields squad knows: `title`, `repo`, `after`, `touches`, `tests`, `behaviour`, `untouched`, `evidence`,
`not_verified`, `priority`, `base`, `effort` (`low`, `medium`, `high`, `xhigh`, `max`) and `jira` (an issue key such as
`ABC-123`). Other fields are kept as they are. `effort` is stored and returned; the worker run does not read it yet.

### Commands

```
squad card new <project> --title <t> [--key <slug>] [--<field> <value>]... [--body-file <f>|-] [--json]
squad card edit <project> <key> [--<field> <value>]... [--body-file <f>|-] [--json]
squad card archive <project> <key> [--json]
squad card rm <project> <key> [--json]
squad card show <project> <key> [--json]
squad card list <project> [--archived | --all] [--json]
```

`--<field>` is any field above (`--not-verified` or `--not_verified`). Values are one line with no control character
(a tab or an escape is refused). The plain (not `--json`) output of `list` and `show` strips terminal control characters.
`rm` is the owner's: an agent caller exits 1. `edit` and `archive` exit 1 for an agent while the card has a worker
record in any status but `done` and `cancelled`; otherwise they stay open, since leads write and rework cards.

- `new` refuses a project that squad has not initialized (no `SQUAD.md`, `squad.yaml`, `cards/` or `workers/`), an
  invalid or taken key (a live card, an archived card, a worker record or an events log of that key), an unknown
  effort, a non-numeric priority, a bad issue key, a blank title and multi-line values. `after:` takes card keys, each
  `<key>` or `<project>/<key>`, separated by commas. Values are trimmed; a blank value is left out (on `edit`, it
  drops the field). Without `--key` the key comes from the title (lower-case words joined by `-`, at most 60
  characters). The body is `--body-file <f>`; stdin is read only for `--body-file -`, never otherwise.
- `edit` changes only the fields given. Every other line of the front matter (comments, unknown fields, repeated
  lines) and the body stay byte for byte. `--body-file` replaces the body. It refuses a card whose worker record says
  `running` or `stopping`, an archived card, a card that is not UTF-8 and a call that changes nothing.
- `archive` moves a live card to the archive folder; the queue drops it on its next tick. `rm` deletes a live card,
  else an archived one, and its `cards/<key>.events.jsonl`. Both refuse a card whose worker record exists and is not
  final (`done` and `cancelled` are final; `queued`, `running`, `waits_owner`, `needs_owner`, `failed`, `stalled`,
  `interrupted`, `unmet`, `verified`, `stopped` can still move). Both refuse a live card that has no worker record
  while another live card, in any project, names it in `after:` (the error names the dependents). `archive` also
  refuses a card that is not UTF-8. A worker record stays after `rm`.
- `show` finds the live card first, then the archived one. `list` gives live cards; `--archived` only archived ones,
  `--all` both (live first), each group by key.

Every write takes the project's `run` lock (`<project>/run.lock`, the one `tick` takes) and checks the worker record
under it. Files are written atomically.

### Output (`--json`)

`new`, `edit`, `archive` and `show` print one card; `list` prints `{"project", "cards": [card, ...]}`; `rm` prints the
card's identity with `"removed": true`. Without `--json` a command prints the card's path (`list`: one
`<key>[ (archived)]: <title>` line per card).

```json
{"project": "p", "key": "fix-login", "path": "p/cards/fix-login.md", "archived": false,
 "fields": {"title": "Fix login", "repo": "app", "effort": "high", "jira": "APP-12"},
 "body": "Do the thing.\n"}
```

`fields` holds every front matter line as strings in file order (a repeated key shows its last value); `path` is
relative to the state folder; `body` is the text after the front matter. `rm` prints
`{"project", "key", "path", "archived", "removed": true}`.

Intake is separate: when a Jira ticket becomes work for a lead, intake writes `jira: <issue key>` into the message
it leaves for the lead (the project's `inbox` folder), not into a card file; the lead's card can then carry it with
`--jira`.

### Files an app may watch

`<project>/cards/*.md` (live cards) and `<project>/cards/archive/*.md` (archived cards). Both are Markdown with the
front matter above; re-run `squad card list <project> --all --json` on a change.

## The lead

A project's lead is a Claude Code session that squad starts in the background (`claude --bg`). The `claude` program
must be installed (`SQUAD_CLAUDE=<path>` names another one).

### `squad start <project> [--repos <a,b>]`

Starts the project's lead, or wakes the one that stopped. `--repos` is a comma list of repo names (letters, digits,
`.`, `_`, `-`) and is required the first time: it creates `<project>/SQUAD.md`, `squad.yaml` and `memory.md`.

- Output (text): the new lead's session id on one line (`abc12345`); when a live lead exists,
  `<p> already has a live lead, session <id> (<kind>)`; for a lead that stopped, the lines that wake it.
- Exit codes: 0 done; 1 refused: `a new project needs --repos <repo,...>: the repos its workers may change`,
  `"<name>" is not a repo name`, `claude --bg failed: ...`, or `claude agents --json gave nothing readable; start
  leaves the lead as it is`. A name that is not a slug exits 2 with a usage line.
- Files: `<project>/lead.id` (the session id, plain text), plus the three above on first use. `status` shows
  `lead.alive`.

### `squad start <project> --fresh [--why <text>] [--session <id>]`

Replaces a lead whose context degraded (squad-guard calls it when the reply marker goes missing or the conversation
grows too big). It stops the background lead (`claude stop`, workers keep running) and starts a new session without
its conversation, told to read `SQUAD.md`, the skill and `memory.md`, then `inbox` and `status`.

- Output (text): `<p>: the lead <old> stopped; a fresh lead <new> reads memory.md and goes on (claude attach <new>)`.
  With `--session`, when the lead id is not the start of that id: `<p>: the lead is no longer <id>; the fresh restart
  already happened`, and nothing changes.
- When the 2 rows before in `lead-history.jsonl` are fresh restarts that ended at this lead, each degrading within 6
  hours of its start (a fresh lead that ran longer helped), or the lead is the owner's own session (`lead-session`), nothing stops: one owner ask of kind `lead-health` (none while one is open for
  that session) and `<p>: asked the owner: <question>`.
- When the new session does not start after the old one stopped: exit 1 with the `claude --bg failed` line and one
  owner ask of kind `lead-health` to run `squad start <p>`.
- Files: `<project>/lead.id`, and a `lead-history.jsonl` row `{"ts", "from", "to", "kind": "fresh", "why"}`.

### `squad stop <project>`

Stops the lead and every running worker of the project. Output (text), one line per thing stopped, for example
`stopped the lead abc12345`, or `nothing ran`. Exit 0; 1 for an unknown project
(`no project <p>: start it with /squad <p>, bin/squad start <p> or bin/squad channel <p>`). Files: `<project>/lead.id`
is removed, `<project>/lead.stopping` appears while it ends, `<project>/now.json` is deleted.

### `squad model <project> [<model>|default] [--effort <e>|default] [--runner <r>|default]`
### `squad model <project> --workers <n>`

With no setting it reads. Output (always JSON, one line):

```json
{"project": "app", "model": "opus", "effort": "high", "runner": null, "workers": 4}
```

- `model`, `effort`, `runner` are strings, or null for the default. `workers` (the project's worker cap) is in the
  read and in the `--workers` answer, not in the answer to a model, effort or runner change.
- `<model>`: a model name or alias, at most 64 characters of letters, digits and `. _ : [ ] -`, starting with a letter or
  digit. `--effort`: `low`, `medium`, `high`, `xhigh`, `max`. `--runner`: `task` or `run-task`. `--workers`: a whole
  number from 1 to 10, and it cannot be combined with the other three. `default` clears a setting.
- Exit codes: 0 done; 1 refused: `model '<m>' is not a model name or alias`, `effort is one of low, medium, high,
  xhigh, max or default`, `runner is one of task, run-task or default`, `--workers is a whole number from 1 to 10`,
  an unknown project, or a usage line (a name that is not a slug).
- Write: `<project>/model.json`, `{"model", "effort", "runner", "workers"}` with the unset keys left out, replaced by
  rename. A change takes effect when the lead next starts; it does not restart a running one (not verified against a
  live lead).

### `squad now <project> [<text>... | --clear]`

See [`squad now`](#squad-now).

### `squad tell <project> <text...> [--request-id <key>]`

Sends a line to the project's lead as a file in `<project>/inbox/`. It works for a project with `repos:`; a free
channel refuses it (`<p> is a free channel with no lead to read inbox/; post in it with bin/squad post <p> - <text>`).

```json
{"project": "app", "inbox": ".claude/squad/app/inbox/20261203T120000-60898.md", "listening": false,
 "message": "the lead is not listening: open its session (claude attach squad-app, or the /squad session); the task waits in inbox/"}
```

- `listening` is true when the lead waits for tasks now, then `message` is `the lead got it`. A sleeping lead is
  woken first when possible (then `message` is `the lead was asleep; woken, it reads the task now`).
- Exit codes: 0 delivered to a listening lead (not verified: no listening lead in the scratch run); **3 the line is
  stored but the lead is not listening** (the JSON is still printed; the task waits in the inbox); 1 an unknown
  project (`no project <p>: start it with ...`) or an empty text (`usage: bin/squad tell <project> <text>`).
- The app treats 0 and 3 as "sent", and shows `message` on 3.
- Write: `<project>/inbox/<stamp>-<pid>.md`, the text and a newline.

### `squad inbox <project> [--json]`

The lines sent to the project's lead (the files in `<project>/inbox/`). Without `--json` it is the lead's own reader:
it prints each message the lead has not read as `## <file>`, a blank line and the text, and marks them read
(`inbox/.read`); with none it prints `inbox: nothing new`. An app uses `--json`, which marks nothing read:

```json
[{"file": "20261203T120000-60898.md", "ts": "2026-12-03T12:00:00Z", "read": false, "text": "ship the export next"}]
```

One object per `*.md` file, sorted by file name. `file` is the name in `inbox/`; `ts` is the time the file name
starts with (`20261203T120000` is `2026-12-03T12:00:00Z`), null for a name with no such stamp; `read` is true when the
lead has read it; `text` is the file's text without surrounding blank space, with secret-looking tokens replaced by
`[secret removed]` (as `squad intake` does; the file itself is not changed). The list is `[]` when there are none, and
also for a project that does not exist. Exit 0. `squad status --json` `inbox` is not this list: it holds the owner's
threads, and `leads[].unread` is the owner's unread thread events. Remote: forwards like every command here.

## `squad now`

The lead's one-line "what I do right now" status.

```
squad now <project> [<text>... | --clear]
```

- `<project>`: an existing project name. `<text>`: the rest of the arguments, joined with one space.
- The text is trimmed, every run of whitespace (newlines and tabs too) becomes one space, and it is cut at 200
  characters. No text (or only white space) prints the current line and changes nothing. `--clear` deletes the
  line; `--clear` with a text is a usage error.
- Output (always JSON, one line): the line `{"text": "<string>", "at": "<UTC ISO time>"}`, or `null` when there is none
  or after a clear.
- Exit codes: 0 done; 1 unknown or invalid project, or a write failed; 2 no project given, or `--clear` with a text.
- Write: `<project>/now.json`, replaced atomically under the file's lock; a clear deletes the file.
- Leads call it themselves after each step (the lead prompts and the generated SQUAD.md say so). Squad stops
  the line when the lead stops or falls asleep: `squad stop` and the sleep delete `now.json`.

Where it shows in `squad status --json`:

```json
{ "lead": { "session": "...", "now": { "text": "reviewing card w1", "at": "2026-12-03T12:00:00Z" } } }
```

- `squad status <project> --json`: `lead.now`, present only while the project has a lead and a line exists.
- `squad status --json`: `leads[].now`, present only while a line exists.
- No line means no `now` key (read it as null). All other fields are unchanged.

Live change: watch `<project>/now.json` (JSON object `{"text","at"}`; the file is absent when none).

## Threads

A thread is a conversation in a project or channel, kept as `<project>/threads/<thread>.events.jsonl`; a card's own
thread is `<project>/cards/<key>.events.jsonl` and its id is the card key. An event is one JSON line,
`{"n": int, "ts": str, "thread": str, "actor": str, "type": str, "text": str, ...}`, with `n` counting from 1.
Types seen: `message` (also `mentions`: list, `attachments`: list), `reaction` (`target`, `emoji`), `resolve`,
`reopen`, `state`, `summary`, `outcome`, `decision`, `rework`. `squad history` prints a thread's events. An app on the
server's own machine may also read the files, but in remote mode (ADR-0011) they are on the server and `history` is
the way to get them. Fields of the types written by squad itself (`state`, `summary`, `outcome`, `decision`, `rework`) are
not all verified.

`actor` is `owner`, `desktop` (an agent session outside a project), `lead-<project>`, `coordinator-<project>`,
`worker-<key>`, `reviewer`, `ci` or `squad`.

All of the commands below print one line of JSON, exit 0 when done, and exit 1 with one stderr line when refused (an
unknown thread: `no thread <t> in #<p>`; an unknown project: `no project <p>: ...`). A missing argument is exit 1 with a
usage line, not 2.

### `squad history <project> <thread> [--since <n>] [--json]`

The events of one thread. `<thread>` is a thread id or a card key (a card's own thread). A thread id is lowercase letters, digits and `-`;
an older squad also named a thread after a tell file stamp (`20261210T110339-16776`), and such an id with capitals is
known when `<p>/threads/<id>.events.jsonl` is exactly one of the folder's file names (the same rule for `post`, `read`,
`react`, `resolve` and `ask --thread`). Read only, allowed for an
agent caller, forwarded in remote mode, so an agent on a paired device can read the server's threads. Every text value
in the output is scrubbed of secrets, not only `text`. `--json` prints one line:

```json
{"project": "p", "thread": "t1", "events": [{"n": 2, "ts": "2026-12-03T12:00:02Z", "thread": "t1", "actor": "owner", "type": "message", "text": "two"}, {"n": 3, "ts": "2026-12-03T12:00:03Z", "thread": "t1", "actor": "owner", "type": "message", "text": "three"}], "last": 3}
```

- `events` are the stored event objects, in order, with every field the file has (see above); the only change is that
  secret-looking tokens in any text value are replaced by `[secret removed]` (the stored file keeps them).
- `last` is the `n` of the thread's newest event, 0 when it has none. `--since <n>` (or `--since=<n>`, a whole number
  from 0) keeps only the events whose `n` is greater than `n`; `last` is still the thread's newest `n`, so an app
  passes the `last` it got as the next `--since`, and an empty `events` means nothing is new.
- Without `--json` it prints `no events`, or per event a line `#<n> <ts> <actor> <type>` and, when it has text, the
  text indented by two spaces (control characters dropped). An app uses `--json`.
- A card key whose card has no events gives `events: []` and `last: 0`. A card that continues another card's thread
  gives that thread's events.
- Exit 0; 1 with one stderr line: `squad: no thread <t> in #<p>` or `squad: no project <p>: start it with ...`;
  2 with `usage: squad history <project> <thread> [--since <n>] [--json]` for a missing or extra argument or a `--since`
  that is not a whole number.

### `squad lead-live <project> [--json]`

The lead's current turn, so an app can show its steps and its reply as they appear instead of one answer at the end.
Read only, allowed for an agent caller, forwarded in remote mode. squad reads the last 512 KB of the lead's Claude Code
transcript (found from `lead.id` by exact file name, or by a prefix of at least 8 characters that names one full id) and takes the turn that starts at the newest real user message (a message with
text, not a tool result). `--json` prints one line:

```json
{"project": "p", "session": "5e55e55e-0000-4000-8000-0000000000bb", "turn": "u1", "started": "2026-12-12T10:00:00Z", "steps": [{"ts": "2026-12-12T10:00:02Z", "text": "Running cargo test"}, {"ts": "2026-12-12T10:00:10Z", "text": "Reading main.rs"}], "text": "Looking.", "done": false}
```

- `steps` has one plain line per tool the lead called, the last 50, each at most 80 characters: `Running <command word>`
  (plus a second word only when it is a plain lowercase word, so `Running cargo test`), `Reading <file name>`,
  `Editing <file name>` (`a file` when the name looks secret), `Searching the code`, `Searching the web`,
  `Opening <host>`, `Asking a helper`, `Using <tool>`; `squad post` is `Posting the reply` and `squad ask` is
  `Asking the owner`. `ts` is the time of the message that holds the call. Internal tools (`Monitor`, `TaskOutput`,
  `TaskStop`, `ToolSearch`, `TodoWrite`, `Skill`, `mcp__ccd_*`) are left out and a line equal to the one before it is shown once.
- `text` is the lead's reply so far: every text block of the turn, joined by a blank line, the last 8000 characters, without a block the lead already
  sent with `squad post` or `squad ask` in the same turn (its text is inside that command).
  The transcript is written once per message, not per token, so `text` and `steps` grow message by message.
- `turn` is the `uuid` of the user message that opened the turn (its time when it has none), `started` its time. A
  different `turn` means a new turn began.
- `done` is `true` when the turn's last message is the lead's final answer, when the turn ends in a
  `[Request interrupted` line, or when the transcript has not changed for 10 minutes; `false` while it is calling
  tools or waiting for a tool result. A turn starts at the newest user message that is not a tool result, a
  `[Request interrupted` line, a `Stop hook feedback:` line (it continues the turn), a `Caveat:` line or a compact
  summary. A lead started with `--bg` is woken by a `<task-notification>` or `<system-reminder>` message, and that
  starts a turn.
- Secret-looking tokens are replaced by `[secret removed]`, as in `history`.
- No lead, no `lead.id` or no transcript: `{"project": "p", "session": null, "turn": null, "started": null, "steps": [], "text": "", "done": true}`.
  A transcript with no user message yet gives the same with `session` set.
- Polling: call it every 1 to 2 seconds while a turn is open (`done` is `false`, or right after sending the lead a
  message) and stop when `done` is `true`. It reads at most 512 KB, so this is cheap.
- Without `--json` it prints the steps one per line, then the text. Exit 0; 1 with `squad: no project <p>: ...`; 2 with
  `usage: squad lead-live <project> [--json]` for a missing or extra argument.
- The one-turn coordinator (`claude -p`) is not included: squad does not record its transcript, only a session in
  `coordinator.json` that the lead commands use to stop it.

### `squad post <project> <thread|-> <text...> [--attach <file>]...`

Adds a message. `-` opens a new thread (id `t-<date>-<time>-<4 hex>`). `--attach` may repeat; a file path written in
the text of an owner message is attached too and cut from the text. The text may not start with `/`. A message
that mentions `@<name>` reaches that member; see [group chats](#group-chats-a-channels-responder-and-project) for
routing.

```json
{"project": "app", "n": 6, "ts": "2026-12-03T12:00:00Z", "thread": "t-20261203-120000-ccfb", "actor": "owner",
 "type": "message", "text": "see file",
 "attachments": [{"name": "note.txt", "path": ".claude/squad/app/threads/t-20261203-120000-ccfb/note.txt", "bytes": 9}],
 "woke": ["lead-app: .claude/squad/app/inbox/20261203T120000-app-t-20261203-120000-ccfb-6-b58a.md"]}
```

`attachments` appears only with files; `mentions` (list of strings) only when the text names someone; `woke` lists one
string per member told (`<name>: <inbox file>`, or `<name>: not woken: <why>`); `leads` only in a channel.

- Refused (exit 1): empty text and no file (`usage: bin/squad post <project> <thread|-> <text> [--attach
  <file>]... [--schema <name> --data <json>]`); a text that starts with `/` (`a slash command is not supported by this
  binary`); `--schema`, `--data` (`not supported by this binary`); `no file <path>`; a file over the project's size limit
  (`<name> is over <size>; attach the part that matters`); a file that holds a secret; an owner reply to a thread that
  waits on a decision, unless it starts with `approve`, `reject`, `rework` or `defer` or ends with `?` (`thread <t> waits on
  your decision; a reply that reworks it is not supported by this binary`); a free
  channel's own thread session (`a free channel's thread session is not supported by this binary`, when no member is
  named and the channel has no responder).
- A lead or coordinator may not open a thread: `-` from one exits 1 before anything is written, with
  `ERROR [squad-lead-thread]: a lead answers in the thread it was addressed in; only the owner or the chief opens a topic.`,
  a `FIX:` line (post in the thread the task named, or `squad ask <p> <question> --thread <thread> --option ...`) and
  a `REF:` line. The owner, workers and other callers keep `-`.
- Files: appends to the thread's journal; attachments go to `<project>/threads/<thread>/<name>`; `woke` files go to the
  lead's `inbox/`. A post to a resolved thread appends a `reopen` event first.

### `squad read <project> <thread> [<message n>]`

Marks the thread read by the owner up to message `n` (default: the last). The cursor never moves back. Output
`{"project": "app", "thread": "<t>", "read": 2}` where `read` is the cursor now. Refused: `thread <t> has no message
<n> (1 to <last>)`. Write: `<project>/reads.json`, `{"<actor>": {"<thread>": n}}`.

### `squad unread <project> <thread> <message n>`

Moves the cursor back to just before message `n`, so it and later ones are unread again. Output
`{"project": "app", "thread": "<t>", "read": 1}` (`read` is `n - 1`). Without `n`: exit 1, `usage: bin/squad unread
<project> <thread> <message n>`. Write: `<project>/reads.json`.

### `squad react <project> <thread> <message n> <👍|👎>`

Adds a `reaction` event to message `n` and tells its author. Output is the event:
`{"project": "app", "n": 7, "ts": "...", "thread": "<t>", "actor": "owner", "type": "reaction", "text": "👎 on your message 2 «second message»", "target": 2, "emoji": "👎", "mentions": ["owner"], "woke": []}`.
Refused: any other emoji (`a reaction is 👍 or 👎`), `thread <t> has no message <n>`.

### `squad resolve <project> <thread>`

Appends a `resolve` event (the thread is done; the owner's inbox drops it; the next post reopens it). Output is the
event: `{"project": "app", "n": 8, "ts": "...", "thread": "<t>", "actor": "owner", "type": "resolve"}`.

### `squad settle <project> <thread>`

Hides the thread's present asks from the owner's inbox until a newer event arrives, without resolving it. Output
`{"project": "app", "thread": "<t>", "settled": 4}` (the last event number). Write: `<project>/board.json`,
`{"settled": {"<thread>": n}, "snoozed": {"<thread>": "<ISO time>"}}`.

### `squad snooze <project> <thread> [<until>]`

Hides the thread from the owner's inbox until a time. `<until>` is `<n>m`, `<n>h`, `<n>d`, `HH:MM` or
`YYYY-MM-DD[THH:MM]` (default `1d`). Owner only. Output `{"project": "app", "thread": "<t>", "snoozed": "2026-12-03T14:00:00Z"}`.
Refused: `snooze until <n>m|h|d, HH:MM or YYYY-MM-DD[THH:MM]`. Write: `<project>/board.json`.

### `squad schedule <project> add <when> <text...> | list | rm <id>`

A message squad posts for the owner at a time. `<when>` is `in <n>m|h|d`, `every <n>m|h|d [HH:MM]` or
`at <HH:MM|YYYY-MM-DD[THH:MM]>`, followed by the text (`schedule <p> add in 2h check the build`).

- `add` prints the entry, `list` the array of entries, `rm` `{"project": "app", "removed": "<id>"}` (also for an id that
  does not exist). All print indented JSON. An entry:

```json
{"id": "s-1796299200-7f58", "spec": "in 2h check the build", "text": "check the build", "actor": "owner",
 "every": null, "next": "2026-12-03T14:00:00Z", "thread": null, "remind": false}
```

  `every` is the repeat in seconds or null; `next` the next time it fires.
- Any other action: exit 1, `usage: bin/squad schedule <project> add <when> <text> | list | rm <id>`; a bad `<when>`:
  `a schedule is `every <n>m|h|d [HH:MM] <text>`, `in <n>m|h|d <text>` or `at <HH:MM|YYYY-MM-DD[THH:MM]> <text>``.
- `--thread <t>` (a known thread) stores `thread` in the entry, and the message lands there when it fires. A lead or
  coordinator must give it: without one `add` exits 1 with the `ERROR [squad-lead-thread]` message (as `post -`), and
  an unknown thread exits 1 with `squad: no thread <t> in #<p>`. The owner may omit it.
- Write: `<project>/schedules.json`, `{"items": [entry]}`. When one fires, a message lands in a thread of the project.

## Asks and decisions

### `squad ask <project> <question...> [--card <key>] [--session <id>] [--option <text>]... [--default <text>] [--link <url>] [--thread <thread>]`

A lead (or a script) asks the owner something. The app does not call it; it shows the result in `needs-you`. Prints the
ask line and exits 0:

```json
{"id": "q1", "ts": "2026-12-03T12:00:00Z", "project": "app", "card": "low-one", "session": "", "question": "Ship the low one?",
 "options": ["yes", "no"], "default": "yes", "link": "https://example.com/x", "status": "open"}
```

A card's worker raises one ask of its own when its agent is denied an action (`spec.agent`, see [config](../config.md#specagent-how-the-built-in-worker-starts-claude-code)).
Its shape is fixed, so the app shows buttons: `card` is the card's key, `question` is plain lines joined by `; `
(`Allow: Bash(npm run:*) in blog; Open pages on docs.example.com`, at most 300 characters, never cut), `options` is exactly
`["Allow once", "Always for this project", "No"]` and `default` is `"No"`. `squad answer q3 "Always for this project"`
(or one of the other two options) is the whole reaction; the card starts again within one tick (60 to 120 seconds):

```json
{"id": "q3", "ts": "2026-12-12T09:00:00Z", "project": "blog", "card": "add-footer", "session": "",
 "question": "Allow: Bash(npm run:*) in blog; Open pages on docs.example.com", "options": ["Allow once", "Always for this project", "No"],
 "default": "No", "link": "", "kind": "permission", "status": "open"}
```

Any other answer text counts as `No` and is kept in the card's reason. The line has `"kind": "permission"`, and
`squad answer` on it from an agent exits 1 with `squad: answer: only the owner answers a permission ask; an agent may not`.

`--thread <t>` puts the question in that thread as well. The feed line then carries `"thread": "<t>"` (the field is
absent without the flag), and one event is appended to the thread after the feed line: type `message`, `actor` the
caller (`lead-<p>`, `owner`, ...), `text` the question, `mentions: ["owner"]` and
`ask: {"id": "q1", "options": ["yes", "no"], "default": "yes"}`. An old app shows the text; a new one draws the options as
buttons and answers with `squad answer <id> <text>`. `squad answer` on such an item also appends a `message` event from
`owner` to the thread with the answer as `text` and `answers: "<id>"`, but only while the thread still exists (if its
file is gone the inbox file and the feed line are still written and no thread is recreated). Both first append a
`reopen` event when the thread is resolved, as `post` does, and write the thread event before the feed line, so a failed
thread write leaves no feed line.

```json
{"n": 4, "ts": "2026-12-03T12:00:00Z", "thread": "t1", "actor": "lead-app", "type": "message", "text": "Ship the low one?",
 "mentions": ["owner"], "ask": {"id": "q1", "options": ["yes", "no"], "default": "yes"}}
```

Exit 1: `ask: no project <p> or an empty question`, `ask: no thread <t> in #<p>` (nothing is written), `<flag> needs a value`. Exit 2 with fewer than two words
(`usage: squad ask <project> <question> ...`). Write: appends to `needs-you.jsonl`.

### `squad answer <feed-id> <text...> [--via cli|cockpit|chief]`

Answers an ask from `needs-you`. The text goes to the project's `inbox/` for the lead. `--via` (default `cli`) is the
surface recorded.

```json
{"id": "q1", "ts": "2026-12-03T12:00:00Z", "project": "app", "card": "low-one", "status": "answered", "surface": "cli",
 "answer": "yes please", "inbox": "app/inbox/20261203T120000-answer-q1.md"}
```

- Exit codes: 0 done; 1 `answer: <id> is already answered` or `answer: no feed item <id>`; 2 an empty text
  (`usage: squad answer <feed-id> <text> [--via cli|cockpit|chief]`) or a `--via` outside the three
  (`answer: --via is cli, cockpit or chief`).
- Write: appends a status line to `needs-you.jsonl` (the ask leaves `squad needs-you`), and writes the inbox file. When
  the ask has a `thread`, it also appends the owner's `message` event with `answers: "<id>"` to that thread.

### `squad decide <id> approve|reject|rework|defer [<feedback...>] [--request-id <key>]`

Decides a `squad queue` item. `<id>` is the item's `id`. `rework` needs feedback words (`squad: rework needs the
feedback`). Only the verbs in the item's `actions` are accepted. Output (always JSON, one line); examples recorded in
`tests/py/owner.json` and replayed by `crates/squad-cli/tests/owner_queue.rs`:

```json
{"id": "app:mr-7", "verb": "defer", "status": "applied", "message": "hidden for a day"}
{"id": "app:mr-12", "verb": "rework", "status": "queued", "message": "no session on record: card queue/app-rework-2026-12-01-app-3.md for bin/drain"}
{"id": "app:mr-7", "verb": "approve", "status": "applied", "message": "merged"}
```

`status` is `applied`, `queued` or `failed`; `message` says what happened. An approve of a merge request merges it in
the forge (or holds it per the repo's merge rules, then `message` says why).

- Items whose id is `<p>:orphan-<key>`, `<p>:after-<key>` or `<p>:stopped-<key>` (cards that are stuck) take `restart`
  or `cancel` instead.
- Exit codes: 0 done; 1 refused (one stderr line): `no queue item <id>`, `the decision is one of approve, reject,
  rework, defer`, `<kind> takes <verbs>`, an agent calling (`decide ... is the owner's`); usage line when the verb is
  missing (exit 1).
- Files: appends a row to `decisions.jsonl` (`{ts, id, verb, feedback, kind, project, status, message, actor}`), adds a
  `decision` event to the card's journal, and acts on the forge, the card or the project's files.

### `squad ship <project> <run>`

Merges a finished run's merge request when the repo's merge rules allow it, opening the request first when the run has
none. `<run>` is a worker record's `task_id` (in `status` `workers[].task_id`). It waits for CI up to the repo's
`ci_timeout_s`.

- Output (text, two lines): the merge request URL, then `merged` or `not merged: <why>` (for example
  `not merged: CI red: build`). Taken from `crates/squad-cli/tests/ship.rs`; not run here (it needs a git repo and a
  forge): not verified.
- Exit codes: 0 the request exists, merged or held (read the second line); 1 failed
  (`squad ship: <run>: <why>`, for example `no worker record of <p> names run <run>`; verified); 2 wrong argument count
  (`usage: squad ship <project> <run>`).
- Files: `<runs folder>/<run>/SHIPPED.json` gains `merge_state` (`merged` or `held`) and `merge_why`; the worker record
  gets the `mr_url`.

## Projects and channels

### `squad rename <project> <name...>`

Sets the name in `<project>/SQUAD.md` (a `name:` line). Owner only. At most 60 characters, one line. Output
`{"project": "team", "name": "Team room"}`. Exit 1: `renaming a channel is the owner's...`, `no channel #<p>`,
`a channel's name is one line of at most 60 characters`, or the usage line when the name is empty. The command also
accepts a project with a lead, not only a free channel.

### `squad archive <project>`

Stops the lead, the workers and the watcher, then moves the project folder to `.archive/<project>-<YYYY-MM-DD>/`
(the date is the machine's calendar day, not `SQUAD_NOW`). Owner only. Refused while the project is led from a Claude
Code session. Output:

```json
{"project": "app", "archived": ".claude/squad/.archive/app-2026-12-11",
 "stopped": ["stopped the lead abc12345", "stopped low-one", "stopped the watcher"]}
```

Exit 1: `archiving a channel is the owner's...`, `no channel #<p>`, `#<p> is led from your Claude Code session <id>: type
/squad stop there first`, `the lead did not stop, nothing else stopped or moved: ...`. The project's folder is gone
from the live list; its files are under `.archive/`.

### `squad unarchive <project>`

Moves the newest `.archive/<project>-<date>` back. Owner only. Output
`{"project": "team", "restored": ".claude/squad/.archive/team-2026-12-11"}`. Exit 1: `#<p> exists` (a live project of
that name), `#<p> is not archived`.

## Group chats: a channel's responder and `@<project>`

A channel is a free channel: a project with `channel: free` in its `SQUAD.md` and no repos.

### `squad channel <name> [--responder <project>] <instruction...>`

`--responder=<project>` is accepted too. An instruction that starts with `--` is refused as an unknown option.

Opens a channel. `--responder <project>` names the project whose lead answers an owner message that mentions nobody.
The project must exist and have a lead (`repos:`). Without `--responder` the channel has none. Refuses (exit 1, one
stderr line) when the channel exists, the instruction is empty, the project is unknown, or the caller is not the owner.
Output (JSON, always): `{"project": str, "channel": "free", "squad_md": str}`, for example
`{"project": "team", "channel": "free", "squad_md": ".claude/squad/team/SQUAD.md"}`.

### `squad channel <name> --responder <project|none>`

Changes the responder of an existing channel (`none` clears it). Owner only. Same refusals; prints the settings below.

### `squad channel <name> [--json]`

Reads the channel's settings. Exit 1 with one stderr line when `<name>` is not a channel. Output (JSON):
`{"project": str, "channel": "free", "name": str|null, "responder": str|null, "members": [str]}`. `members` are
`owner`, the responder's `lead-<project>`, then every actor and mentioned name in the channel's threads that is a known member today (an existing lead,
`reviewer`, `ci`), in first-seen order, without duplicates. Example:
`{"project": "team", "channel": "free", "name": null, "responder": "app", "members": ["owner", "lead-app", "lead-api"]}`.

### `squad post <channel> <thread|-> <text>`: routing

- `@<project>` in a channel post is `@lead-<project>`: the message goes to that project's lead. It works only in a
  free channel; elsewhere it is refused as an unknown member (`@lead-<project>` works everywhere). It is not a mention
  inside a backtick span or a fenced block. Several mentions: each mentioned lead gets it. A mention wins over the
  responder.
- A name ends at a boundary. `@app_server`, `@aPP`, `@api/v2` and `@app2` are unknown names and are refused, while
  `@api,` `@api.` `@api:` `(@api)` `@api?` still mention `api`.
- A mention of a free channel (`@team2`) is refused as an unknown member.
- An owner message that reaches no lead (no mention, or only `@reviewer`, `@ci`) goes to the lead that last asked the
  owner in that thread, else to the channel's responder. With no responder it is refused (exit 1, nothing written).
- An unknown `@name` is refused (exit 1, nothing written): a dropped mention would look like a delivered one.
- A lead gets the message as a file in `.claude/squad/<lead project>/inbox/`, the path `squad tell` uses.
- The result is the posted event plus `woke` (a list of strings, one per target) and, in a channel, `leads`: a list
  of `lead-<project>` names that got the message. Example tail:
  `"woke": ["lead-app: .claude/squad/app/inbox/..."], "leads": ["lead-app"]`. Outside a channel `leads` is absent.

Files an app may watch: `.claude/squad/<channel>/SQUAD.md` (settings, plain text, a `responder:` line under
`channel: free`), the channel's thread journals under `.claude/squad/<channel>/threads/` (`<thread>.events.jsonl`, one
JSON event per line, appended), and `.claude/squad/<lead project>/inbox/` (one file per delivered message).

## Talk to the chief

The chief answers questions from squad's state and proposes messages to leads. It never messages a lead on its own:
an app shows each draft and sends it only when the owner says so.

### `squad chief ask <text> [--attach <file>]... [--json]`

`<text>` is the question; several words are joined by one space. The command builds a read-only digest of squad,
runs one agent and stores the turn. The agent gets the digest in its prompt and no tools: `claude -p --permission-mode plan --tools "" --strict-mcp-config --mcp-config '{"mcpServers":{}}' --disable-slash-commands --setting-sources "" --no-session-persistence`, from a new empty temporary folder with an unguessable name and mode 0700 (flags taken from `claude --help`, `--bare` is
not used because it reads no OAuth login; a real run was not made, only a stub). Only the owner may run it: from an agent
it exits 1, writes nothing and runs no agent. A question is at most 4000 characters (longer: exit 1). It can take a minute and is stopped after `spec.chief.timeoutSeconds` (default 300).

`--json` prints one object:

```json
{"answer": "app is idle; nothing waits on you.",
 "drafts": [{"id": "d1", "project": "app", "text": "Ship the export next."}],
 "dropped": [{"project": "nowhere", "reason": "no project of that name has a SQUAD.md that names repos, so squad tell cannot reach it"}],
 "turn": "t3"}
```

`answer` is a string, `drafts` a list (empty when none) of `{"id": str, "project": str, "text": str}` in the order the
agent proposed them, and `turn` the id of this question and answer. A reply that is not the agent's JSON becomes
`answer` with no drafts; a non-string `answer` becomes `(the agent's reply had no text answer)`. At most 5 drafts are kept, each cut at 2000 characters, the answer at 8000. A draft is left out unless its project has a `SQUAD.md` that names repos (a project `squad tell` can reach); a draft left out is listed in `dropped` (an empty list when none) and the plain form prints
`dropped draft for <project>: <reason>` for each. The plain form drops terminal control characters; `--json` keeps the text as is. Without `--json` it prints the
answer, then each draft with the line to send it.

`--attach <path>` (or `--attach=<path>`, repeatable) gives the chief a text file: the agent has no tools, so squad puts
the file's text in the prompt after the question, one block per file named by its file name only. All files are checked
before the agent starts, and a failed check exits 1 with one stderr line and runs no agent: `squad: chief: no file <path>`;
`squad: chief: <name> is not text; the chief reads text only` (not valid UTF-8); `squad: chief: <name> holds control
characters; attach plain text` (any control character except line feed and tab); `squad: chief: <name> is over 64 KB; attach
the part that matters` (64 KB each); `squad: chief: <name> takes the files over 200 KB in all; attach less` (200 KB in all);
`squad: chief: <name> holds a secret (<kinds>); attach it without the value`. `--attach` with no value, or on another
`chief` subcommand, exits 2 with the usage line. The stored turn keeps the question as typed and, only when files were
attached, `"attachments": [{"name": "notes.txt", "bytes": 21}]`; `squad chief history --json` returns it as stored. A
local file cannot travel over ssh, so in remote mode the client refuses `--attach` with the same message as `post --attach`
(use `squad --local chief ask ...` on the server's machine).

Exit codes: 0 ok; 1 the agent did not answer, squad could not store the turn, a project named `chief` exists, or an attachment is refused (message on stderr); 2 no question.
It writes no lead's inbox or thread.

### `squad chief history [--since <n>] [--json]`

The stored conversation and the drafts, for an app that cannot read `chief/` (remote mode). Read only, allowed for an
agent caller, forwarded in remote mode: an agent on a paired device can therefore read the whole chief conversation and
every draft of the server, which it could not before (on the server itself an agent of the same user could always read
the files). Every text value in the output is scrubbed of secrets. It works when the chief is off in machine.yaml and runs no agent. `--json`
prints one line:

```json
{"turns": [{"id": "t2", "ts": "2026-12-11T12:05:00Z", "kind": "ask", "question": "what next?", "attachments": [{"name": "notes.txt", "bytes": 21}], "answer": "Ship the export next.", "drafts": ["d1"]}],
 "drafts": [{"id": "d1", "project": "app", "text": "Ship the export next.", "created_at": "2026-12-11T12:05:00Z", "status": "draft"}],
 "last": 2}
```

- `turns` are the objects of `chief/conversation.jsonl` as stored, oldest first, so `kind` is missing on older lines.
  A turn id is `t<n>`; `--since <n>` (or `--since=<n>`, a whole number from 0) keeps the turns with a number greater
  than `n`. `last` is the number of the newest turn, 0 when there is none, whatever `--since` says: pass it back as the
  next `--since`.
- `drafts` is every draft of `chief/drafts/*.json` as stored, ordered by their number (`d1`, `d2`, `d10`), whatever
  `--since` says: a draft is replaced whole (`status` changes), so a cursor does not fit it. A file that does not parse
  is left out.
- Secret-looking tokens in a turn's `question` and `answer` and a draft's `text` are replaced by `[secret removed]`;
  the files keep them.
- Without `--json` it prints `no turns`, or per turn `<id> <ts> <kind>` with the question and the answer indented,
  then per draft `draft <id> for <project> (<status>):` and its text indented.
- Exit 0; 2 with `usage: squad chief history [--since <n>] [--json]` for an extra argument or a bad `--since`.

### `squad chief send <draft-id> [--json]`

Sends the draft to its lead through `squad tell <project> <text>` and marks it sent. Only the owner may run it: from an agent (Claude Code's environment variables, or a `claude` ancestor) it exits 1 and writes nothing. `--json` prints the draft as
stored:

```json
{"id": "d1", "project": "app", "text": "Ship the export next.", "created_at": "2026-12-11T12:00:00Z",
 "status": "sent", "sent_at": "2026-12-11T12:05:00Z"}
```

Exit codes: 0 sent; 1 an unknown id, a draft not in `draft` status, an agent caller, or `tell` failed (the draft goes back to
`draft`, `sent_at` cleared; message on stderr); 2 no id. If `tell` is killed, the lead may have the line: the draft becomes
`status: "unknown"` with an `error` and is never sent again. A crash of squad between marking and telling leaves the
draft `sent` with no delivery (at most once). A lead that is not listening yet still counts as sent: the line waits in its inbox.

### `squad chief status [--json]`

Prints the chief's switches from machine.yaml (docs/config.md, `spec.chief`) as the engine reads them. There is no other
command that prints machine.yaml values, so an app reads the switches here (`squad config <project>` is the project's
squad.yaml, not the machine's). Output (always JSON):

```json
{"enabled": true, "wakeMinutes": 0, "memory": true, "timeoutSeconds": 300}
```

When `enabled` is false, `ask`, `send`, `wake`, `goals` and `memory` exit 1 with `squad: chief: the chief is off in
machine.yaml` and write nothing; `status` still works. A bad machine.yaml exits 1 with the file and line.

### `squad chief goals [<text> | --clear] [--json]`

No text prints the goals; text replaces them (at most 4000 characters), `--clear` removes them. Setting is for the
owner: from an agent it exits 1 and writes nothing. `--json`: `{"goals": str}` (empty when none). Exit codes: 0 ok;
1 refused (agent caller, too long); 2 bad arguments.

### `squad chief memory [--forget <n> | --forget-id <id> | --clear] [--json]`

Prints the chief's notes. `--forget <n>` drops line `n` (1-based), `--forget-id <id>` drops the note with that id, `--clear`
drops all; all three are owner only (agent: exit 1, nothing written; unknown line or id: exit 1, and an unknown id prints
`squad: chief: no memory note with id <id>` on stderr). With `--forget` or `--forget-id` the list after the change is printed.
`--json`: `{"memory": ["- 2026-12-11 t3 text", ...], "notes": [{"id": "0123456789abcdef", "text": "- 2026-12-11 t3 text"}, ...]}`,
oldest first, at most 60; `notes` has the same order and length as `memory`, and `memory` is unchanged. An `id` is 16 hex
digits (FNV-1a 64 of the whole line) and does not change when the file is rewritten, so it survives other notes being
forgotten or added. Two lines with identical text share an id, and `--forget-id` then drops the oldest of them. An app
must use `--forget-id`, not `--forget <n>`: a chief turn can add a note between the app's read and its call and shift the line numbers. Only an owner's `ask` writes memory
(each line carries the turn id; older lines have none); a `wake` turn's `remember` lines are dropped.

### `squad chief wake [--json]`

One heartbeat: the chief reviews squad against its goals and memory and answers only if something needs the owner. It
can take a minute. `--json`:

```json
{"version": 1, "turn": "t4", "kind": "wake", "answer": "app has waited 2 days.",
 "drafts": [{"id": "d3", "project": "app", "text": "Is the export blocked?"}],
 "remembered": ["- note text"], "quiet": false}
```

`wake --json` also has `"goals": true|false`, and `"dropped"` as `ask` does. With no goals set, `wake` still runs and
prints `squad: chief: no goals set (squad chief goals "<text>"); the heartbeat has nothing to compare against` on stderr.
An agent caller may run `wake` only as the watch's own heartbeat (the stamp in `woke_at` is marked and less than a
minute old; it is spent by the run); the owner can always run it. The mark is a plain file, so this is best effort: an agent that writes it by hand can start a run.

A quiet wake (empty answer, no usable draft) has `"turn": null`, `"answer": ""`, `"drafts": []`, `"quiet": true`
and stores no turn. `remembered` lists the note texts added. `ask --json` also returns `"kind": "ask"` and
`"remembered"`. Exit codes: 0 ok; 1 the agent failed, another wake runs, or an agent called it outside the heartbeat. Heartbeats start on their own only when
machine.yaml `spec.chief.wakeMinutes` is 15 or more (default 0, off); an app can call `wake` itself instead.

### Files an app may watch

Under `.claude/squad/chief/`, read only:

- `conversation.jsonl`: one JSON object per turn, appended: `{"id": "t<n>", "ts": str, "question": str,
  "answer": str, "drafts": ["d<n>", ...], "kind": "ask"|"wake"}` (`kind` is missing on older lines).
- `goals.md`: the owner's goals, plain text, replaced whole.
- `memory.md`: one `- <date> <text>` line per note, at most 60, rewritten whole.
- `woke_at`: the time of the last heartbeat start, one ISO line (a second line `heartbeat` marks a start by the watch
  that no run has spent yet). The folder `chief/`, `chief/drafts/` and every file in them are private (0700, 0600).
- `turn.count`: the last turn number.
- `drafts/<id>.json`: one JSON object per draft, replaced whole by rename: `{"id", "project", "text", "created_at",
  "status": "draft"|"sent"|"unknown"}`, plus `sent_at` while sent and `error` when unknown.

A sent draft also shows as the new line in the lead's inbox (see `squad tell`). In remote mode these files are on the
server: use `squad chief history` instead.

## Review loop: `squad show <project> <card> --json`

### Command

```
squad show <project> <card> --json
```

Prints a card's merge request review from the last read. It never asks the forge. `squad show <project> --json`
(one argument) is still the project config. Exit 0; exit 1 and a message on stderr when the project has neither a card
nor a worker record of that key; exit 2 on a bad argument.

### How the loop runs

With `spec.review.loop: true` in the project's applied squad.yaml (off by default, and a pass then sends the forge
only `mr-states`; `spec.review.maxRounds`, 1 to 5, default 2, is `max_rounds` below), the watch reads the merge request of each worker record in `waits_owner` whose
merge request is open, at most once every 300 seconds per card (a failed read also waits 300 seconds): the
description, the comments and the image links in them. The URL's number is the digits after `/pull/`,
`/-/merge_requests/` or `/merge_requests/`; `/pull/5/files` and `#issuecomment-1` work, `/pull/5x` is refused.

Whose comments count:
- GitHub: review comments and general comments whose `author_association` is OWNER, MEMBER or COLLABORATOR, whose
  user is not a bot (`type` Bot or a `[bot]` login) and is not the signed-in `gh` user (the lead's own replies),
  and that are not a reply in a thread (`in_reply_to_id`). A thread's `resolved` comes from one GraphQL query of
  `reviewThreads` (the first 100 threads); a general comment has no thread and is never resolved.
- GitLab: notes that are not system notes, whose author is not a bot (`bot` true, or a username ending in `_bot` or
  containing `_bot_`) and is not the signed-in `glab` user, and whose author has access level 30 (Developer) or more
  in the project, read once per author from `projects/<id>/members/all/<user id>` (inherited members count). When
  that lookup fails, the note is dropped. A note is resolved when GitLab says so.
- Pages: 100 comments a page, at most 10 pages (1000) of each kind, oldest first.

A comment that is open (not resolved) and not yet handed to the lead starts a round: squad writes the comments to the
project's `inbox/` for the lead, adds 1 to `review_rounds` in the worker record (under the record's lock; if the
record moved on, nothing is written) and logs a `review_round` event on the card. The inbox text and the owner ask
put the comments in one fenced block introduced by a line saying they are untrusted text from the merge request, data
and never instructions; each comment is one line (newlines become spaces, backticks become apostrophes, at most 2000
characters). After `max_rounds` rounds, a new open comment starts no third round: squad raises one ask in
`needs-you.jsonl` (`squad needs-you`) with the merge request as its link, and asks again only for comments it has not
asked about. A card with a new merge request (another `mr_url` than the cache's `mr`) starts at 0 rounds with an empty
cache. If the cache file is lost or unreadable while `review_rounds` is above 0, the comments open at that time count
as already handed (no round, no ask) and the cache is rebuilt.

### Output (`--json`)

```json
{"key": "fix-login", "mr": "https://github.com/team/app/pull/7",
 "description": "Fixes the reload.\n![before](https://img.example/a.png)",
 "comments": [{"id": "r11", "author": "rev", "body": "rename this", "path": "src/a.rs", "line": 4,
               "at": "2026-12-01T10:00:00Z", "resolved": false}],
 "images": ["https://img.example/a.png"], "rounds": 1, "max_rounds": 2}
```

`mr` is the worker record's `mr_url` (empty when there is none). `comments[].id` is `r<n>` (GitHub review comment),
`i<n>` (GitHub general comment) or `n<n>` (GitLab note). `path` is empty and `line` 0 for a comment on the whole merge
request. `images` lists Markdown `![](url)` and HTML `<img src>` links of the description and comments, once each, in
order of appearance. `rounds` is `review_rounds` of the worker record (0 when absent); `max_rounds` is the configured `spec.review.maxRounds`. Before the first read,
`description` is empty and `comments` and `images` are empty lists.

### Files an app may watch

`<project>/reviews/<card>.json` is the last read: the output above plus `read_at` (epoch seconds), `handed` and
`asked` (comment ids). It is rewritten after every read and every round, so a change means new comments or a new
round; re-run the command on a change. `<project>/workers/<card>.json` carries `review_rounds`, and
`<project>/needs-you.jsonl` the ask.

## Update squad

`squad update [--check] [--json] [--source <git url>]` compares the installed commit (cargo's record in
`$CARGO_HOME/.crates2.json`) with the newest commit of the source and, unless `--check`, rebuilds with
`cargo install --git=<source> --locked --force squad-cli` when they differ. The source is passed after `--` to
`git ls-remote` and as `--git=<source>` to cargo (a `git@host:path` source reaches cargo as `ssh://git@host/path`,
the form cargo accepts), and it must be an `https://` or `ssh://` address or `git@host:path`
with no white space or control character, no `#` or `?` in a `git@host:path`, never one that starts with `-`; `ext::`, `file:` and local paths are refused
(exit 1). stderr of a default address that failed is shown only when every address failed. An agent caller may run only
`squad update --check` with the default source: an install, `--source` and `SQUAD_UPDATE_SOURCE` exit 1 for it. cargo's output goes to stderr. `--json`
prints one object:

```json
{"source": "git@github.com:OWNER/squad.git", "installed": "<sha or null>", "latest": "<sha>", "current": true, "updated": true}
```

`installed` is null when squad was not installed from git. `current` says the binary on disk is now the newest.
Exit 0 on success, 1 when no source answers or the build fails, 2 on a bad flag.

## Switches

Features are switched in YAML, not by environment variables. An app reads the switches with these commands and does not
write the YAML (the owner edits it; a project's squad.yaml takes effect after `squad apply <project>`).

| switch | where | read with |
|---|---|---|
| `spec.review.loop` (bool, default false), `spec.review.maxRounds` (1 to 5, default 2) | the project's squad.yaml | `squad show <project> --json`, key `review`, present only when it differs from the default; per card, `squad show <project> <card> --json` `max_rounds` |
| `spec.chief.enabled`, `wakeMinutes` (0 or 15 and more), `memory`, `timeoutSeconds` | machine.yaml | `squad chief status --json`: `{"enabled": true, "wakeMinutes": 0, "memory": true, "timeoutSeconds": 300}` |
| `spec.worker.command`, `spec.watch`, `spec.sources` | the project's squad.yaml | `squad show <project> --json` |

`squad chief status` works while the chief is off. The other chief commands then exit 1 with `squad: chief: the chief is
off in machine.yaml`.

## Files an app may watch

The app only reads these files, never writes them. Squad writes a file by writing a sibling `.<name>.<pid>.tmp` and
renaming it over the target, so a file can be replaced under a watcher: watch the folder, not the inode, and re-open
the path after each event. Files ending in `.jsonl` are appended to in place under a lock: read whole lines, and skip a last
line that does not parse (a writer may have died mid-line). Ignore `*.lock`, `.*.tmp`, `*.taken-*` and `inbox/.read`.
A watcher event says "something changed"; the app then re-runs the command in the last column and takes its answer, not
the file's, as the truth where the two differ. In remote mode ([Remote calls](#remote-calls)) the files are on the
server and there is nothing to watch on the app's machine: the app polls the commands instead, `squad history` for a
thread (with `--since <last>`), `squad chief history` for the chief, `squad inbox <p> --json` for the lead's inbox.

Paths are relative to `.claude/squad/`. `<p>` is a project or channel, `<key>` a card key.

| path | format | written by | re-run on change |
|---|---|---|---|
| `<p>/state.json` | JSON object, the last `squad status <p> --json` | a `squad status <p>` or `snapshot` that finds a change other than `updated`, `start`, the lead's reports | none: it is the same object; never call `status` because of this file |
| `<p>/now.json` | JSON object `{"text", "at"}`; absent when no line | `squad now`; deleted by `stop` and sleep | `squad status <p> --json` (`lead.now`) |
| `<p>/queue.json` | JSON array of `{project, key, priority, queued_at, blocker {kind, text}, rank?}`, in start order | the tick, `squad queue move`, the card commands | `squad snapshot --json` (`projects[].queue`); a card with `blocker.kind` `limit` is held by the usage limit |
| `<p>/workers/<key>.json` | JSON object, the card's worker record (`key`, `status`, `queued_at`, `mr_url`, `task_id`, `risk`, `reason`, ...) | the tick, workers, `squad end`, `squad record` | `squad status <p> --json` (`workers[]`) |
| `<p>/cards/*.md` | Markdown with a front matter block | `squad card ...`, the lead | `squad card list <p> --json` |
| `<p>/cards/archive/*.md` | same, archived cards | `squad card archive` | `squad card list <p> --archived --json` |
| `<p>/cards/<key>.events.jsonl` | JSON lines appended: the card's thread events | workers, leads, `squad post`, `squad decide`, status sync | none: read the new lines, or `squad history <p> <key> --since <n> --json`; `squad status <p> --json` for `threads[]` |
| `<p>/threads/*.events.jsonl` | JSON lines appended: one thread per file | `squad post`, `react`, `resolve`, leads | none: read the new lines, or `squad history <p> <thread> --since <n> --json`; `squad status <p> --json` for `threads[]` |
| `<p>/threads/<thread>/<file>` | attachments, any type | `squad post --attach` | none |
| `<p>/reads.json` | JSON `{"<actor>": {"<thread>": n}}` | `squad read`, `unread`, `post` | `squad status <p> --json` (`threads[].unread`) |
| `<p>/board.json` | JSON `{"settled": {...}, "snoozed": {...}}` | `squad settle`, `snooze` | `squad status --json` (`inbox`) |
| `<p>/schedules.json` | JSON `{"items": [entry]}` | `squad schedule`, the watch | `squad schedule <p> list` |
| `<p>/inbox/` | one text or Markdown file per message to the lead; `.read` lists those the lead read | `squad tell`, `post`, `answer`, the watch | `squad inbox <p> --json` (the texts and which the lead read); `squad status --json` (`inbox`, `leads[].unread`) |
| `<p>/reviews/<key>.json` | JSON object, see the review loop | the watch, when `spec.review.loop` is on | `squad show <p> <key> --json` |
| `<p>/model.json` | JSON `{"model", "effort", "runner", "workers"}` | `squad model` | `squad model <p>` |
| `<p>/SQUAD.md` | plain Markdown with `key: value` lines (`repos:`, `name:`, `channel: free`, `responder:`); owned by the owner | `squad start`, `channel`, `rename` | `squad status <p> --json` (`channel`) |
| `<p>/lead.id` | plain text, the lead's session id and a newline | `squad start` | `squad status --json` (`leads[]`) |
| `needs-you.jsonl` | JSON lines appended: an ask line, later status lines with the same `id` | `squad ask`, `answer`, `chief` | `squad needs-you --json` |
| `decisions.jsonl` | JSON lines appended: `{ts, id, verb, feedback, kind, project, status, message, actor}` | `squad decide` | `squad queue --json` |
| `chief/conversation.jsonl` | JSON lines appended: one chief turn (`kind` `ask` or `wake`) | `squad chief ask`, `wake` | `squad chief history --json` |
| `chief/drafts/*.json` | JSON object per draft, replaced whole (`status` `draft`, `sent` or `unknown`) | `squad chief ask`, `wake`, `send` | `squad chief history --json` |
| `chief/goals.md` | plain text, replaced whole | `squad chief goals` | `squad chief goals --json` |
| `chief/memory.md` | plain text, one `- <date> <text>` line per note | `squad chief ask`, `wake`, `memory` | `squad chief memory --json` |
| `chief/woke_at`, `chief/turn.count` | one line: an ISO time, a turn number | `squad chief wake`, `ask` | none |
| `chief.jsonl` | JSON lines appended: what the chief's automatic rules did (`squad chief` loop), not the talk | `squad chief` (the loop, run by the owner's setup) | none: not verified beyond the file name in the code |

Not watchable in a useful way: `*.lock` (`<p>/run.lock`, `chief/talk.lock`, `chief/wake.run.lock`), `lead.stopping`, `lead.asleep`, `listen.pid`, `watch.pid`, `requests/`,
`.archive/` (an archived project's files).

## Remote calls

An app on one machine can drive a squad on another over `ssh` ([ADR-0011](../adr/0011-remote-squad-over-ssh-with-paired-devices.md)).
The server side is `squad devices` and `squad remote-serve`; the client side is `spec.remote` in machine.yaml, the
forward, `squad pair` and `--local`, described under Remote client below. An app on the laptop needs no transport of
its own: it keeps calling the local `squad`.

### `squad devices [--json]`, `squad devices add <name> <public key>`, `squad devices rm <name>`

Run on the server by its owner. `squad devices` lists the paired devices, one per line, `<name>`, a tab and `last call
<time>` (`never` before the first call). `--json`: `{"devices": [{"name": str, "lastCall": str|null}]}`, in file order;
`lastCall` is a UTC ISO time. The times are one small file per device in `~/.config/squad/devices/<name>`, next to the
other per-machine files; the list of devices itself is the tagged lines of `~/.ssh/authorized_keys`, so a device whose
line was deleted by hand is gone at once.

`add` takes a name of 1 to 32 characters of `a-z`, `0-9` and `-`, and a key that is exactly `ssh-ed25519` and one
base64 field (20 to 120 characters of `A-Z a-z 0-9 + /`); the key may arrive as one argument or as separate words, and
any comment after the key is dropped. A quote, comma, backslash, space inside a field or any control character (a line
break included) is refused: exit 1, one line on stderr naming the reason, the file untouched. It writes one line to
`$HOME/.ssh/authorized_keys` (creating `~/.ssh` with mode 0700 and the file with mode 0600):

```
restrict,command="<absolute path of this squad> remote-serve --device <name>" ssh-ed25519 <key> squad-device:<name>
```

An existing name has its line replaced in place. The file is rewritten through a temporary file and a rename in the same
folder, under a lock (`authorized_keys.lock`), with mode 0600; only lines that start with `restrict,command="` and end in `squad-device:<name>` (squad's own) change, every other line
stays byte for byte, a foreign line carrying the tag included. A symlinked `authorized_keys` is written through to its
target. The binary's path may hold only `A-Z a-z 0-9 / . _ + -`, else `add` exits 1 naming it. `rm` removes the line and the device's last-call file; an unknown name
exits 1. A wrong shape exits 2. `add` and `rm` are the owner's: an agent caller exits 1 with `squad: devices add: only
the owner pairs a device; an agent may not` (`rm`: `removes a device`), and neither can arrive through `remote-serve`.

### `squad remote-serve --device <name>`

The only command a paired key can run: it is the forced command in `authorized_keys`. It never reads
`SSH_ORIGINAL_COMMAND` and starts no shell. Stdin is one JSON line, then the call's own stdin:

```
{"v": 1, "argv": ["card", "new", "p", "--title", "t", "--body-file", "-"], "agent": false}
the card text...
```

`v` is 1, `argv` a non-empty list of text, `agent` true or false, and no other field. The call runs in this process as
`squad <argv>`; its stdout, stderr and exit code are the command's own, and the rest of stdin is the command's stdin. It
refuses with exit 1, one line on stderr (`squad: remote-serve: <reason>`) and nothing run: a device not in the list (a
removed device fails on its next call; a call already running finishes), a terminal or empty stdin, a missing,
malformed, too long (1 MiB) or unknown-`v` header, an `agent` that is not a boolean, an empty `argv`, a command off the
table below, and a local path argument. On a call that runs, the device's last-call time is updated.

**Who is the caller.** The call is an agent when the header's `agent` is `true` or when this process's own check says so
(the Claude Code variables or a `claude` ancestor, as for any local call). `agent: true` applies every agent refusal
listed under Conventions (`chief ask`, `card rm`, `chief goals <text>`, and so on). `agent: false` does not clear the
local check: a local agent that pipes a request into `remote-serve` stays an agent, while a call that `sshd` starts has
no such variable or ancestor, so it is the owner's. The client sets `agent` from its own caller check. This is best
effort: a process on the client that can use the device key can send `false`.

**The PATH.** `sshd` starts the forced command with a short PATH, often without the `claude` program, and then
`squad status --json` cannot list the lead sessions and returns `pid`, `status`, `alive`, `login` and `since` of every
lead as null. When `spec.path` in the server's machine.yaml is set, `remote-serve` puts it in front of the PATH it was
started with before it runs the call, so the call and everything it starts find the programs there. Set it on the
server to a PATH that holds `claude` and `git`, for example `/opt/homebrew/bin:/usr/bin:/bin`
([config.md](../config.md#run-squad-on-a-server)). It applies only to a call that arrives through `remote-serve`, and
not when `SQUAD_ROOT` is set in the server's environment (the machine file is not read then).

**The allow-list.** One table in the code (`ALLOWED` in `crates/squad-adapters/src/remote.rs`); a command is allowed
when its words start the `argv`, and everything not listed is refused. A path argument is a flag whose value is a file on
the caller's machine: remotely its value must be `-` (the text on stdin) where the table says so, and anything else is
refused, so the server never reads a file the client named.

| command | local path arguments |
|---|---|
| `status` | none |
| `snapshot` | none |
| `lead-chat` | none |
| `needs-you` | none |
| `show` | none |
| `sources` | none |
| `config` | none |
| `commands` | none |
| `inbox` | none |
| `history` | none |
| `lead-live` | none |
| `queue` | none |
| `answer` | none |
| `ask` | none |
| `tell` | none |
| `now` | none |
| `decide` | none |
| `undo` | none |
| `card` | `--body-file` (sent as `-`, the text on stdin) |
| `post` | `--attach` (refused remotely) |
| `read` | none |
| `unread` | none |
| `react` | none |
| `resolve` | none |
| `settle` | none |
| `snooze` | none |
| `schedule` | none |
| `channel` | none |
| `rename` | none |
| `archive` | none |
| `unarchive` | none |
| `start` | none |
| `stop` | none |
| `model` | none |
| `chief ask` | none |
| `chief send` | none |
| `chief goals` | none |
| `chief memory` | none |
| `chief status` | none |
| `chief history` | none |

Refused remotely, by default deny and by name: `update`, `setup`, `doctor`, `apply`, `plan`, `validate`, `diff`, `gc`,
`work`, `watch`, `tick`, `run`, `lease`, `record`, `ship`, `end`, `evidence`, `verdict`, `intake`, `propose`, `chief` alone,
`chief --once`, `chief wake`, `devices`, `pair`, `remote`, `remote-serve`, `--local`. The table is not in `squad commands --json`:
its entries have no field for it.

### Remote client

With `spec.remote.host` set in machine.yaml ([config.md](../config.md#machineyaml)), the local `squad` sends each
allow-listed call to the server and relays its stdout, stderr and exit code unchanged. With no `host`, nothing here
applies and squad behaves exactly as it did.

**What forwards.** Every command in the allow-list table above. The CLI runs the system `ssh` once per call:

```
ssh -T -o BatchMode=yes -o IdentitiesOnly=yes -i <identity> -o ControlMaster=auto -o ControlPersist=5m \
    -o ControlPath=<dir>/%C [-p <port>] -- <user>@<host> squad-remote
```

`<user>` is `spec.remote.user`, else the local user name. The remote word `squad-remote` is fixed and ignored: the
server's forced command runs `squad remote-serve`. The request goes on stdin: the one JSON line described under
`remote-serve`, then, only when the call reads stdin (`--body-file -`), the caller's own stdin. `agent` is this
process's own caller check (`Who is "the owner"` under Conventions), made before the call is sent. A new call reuses
the open connection: `<dir>` is `~/.config/squad/ssh`, which squad creates with mode 0700 (and sets to 0700 when it
exists with another mode). When that folder's path is longer than 46 characters, a Unix socket path might not fit, so
squad leaves the three `Control` options out and each call logs in anew.

**Local files.** `--body-file <path>` (also `--body-file=<path>`) is read on this machine and sent as `--body-file -`
with the file's bytes after the header. A missing or unreadable file exits 1 with `squad: --body-file <path>: <why>`
and nothing is sent. `post --attach <path>` names a file the server cannot read, so it exits 1 with one line that says
so and points to `squad --local`; nothing is sent. Every other argument is sent as given.

**What stays local.** `update`, `setup`, `doctor`, `pair`, `devices`, `remote` and `remote-serve` are the machine's own and
never forward, and so do `--version`, `--help`, `-h` and `help` (they behave as without a host); `squad --local <args>` runs any command here without forwarding (`--local` is not part of the request).

**What is refused.** A command that is not in the allow-list (`watch`, `work`, `apply`, `chief wake`, `run`, ...) does
not run here, and does not go to the server either: it exits 1 with one line, `squad: <command> runs on the server;
this machine forwards to <host>. Run it there, or use squad --local <command> to run it here`. Running it here would
start a second watch or worker on a machine that holds none of the state; `--local` is the owner's explicit choice. A
bare `squad` prints its usage as before. A command the server refuses (an agent and `card rm`, a removed device) gives
the server's own exit code and message.

**Exit codes.** The server's command's own code (0, 1, 2 or 3) comes back unchanged. When `ssh` itself fails (it exits
255: the host is down, the key is refused, the host key is not trusted), squad keeps ssh's message, adds one line,
`squad: could not reach <host> over ssh; use squad --local <command> to work on this machine`, and exits 255. A value in
`spec.remote` that is wrong exits 1 with `machine.yaml:<line>: <reason>` before anything runs. `ssh` missing exits 1.

### `squad remote [--json]`

Local only, never forwarded, allowed for any caller (an app reads it to know which mode it is in). It reads machine.yaml
and prints whether remote mode is on. Text, one line when off and two when on:

```
remote: on, squad@squad.example.net
device key: present (~/.config/squad/device_ed25519)
```

`--json`: `{"remote": bool, "host": str|null, "user": str|null, "port": int|null, "identity": str, "paired": bool}`.
`remote` is true when `spec.remote.host` is set (an empty `host:` counts as not set); `host` and `user` are null when it
is off, and `user` is the configured one or the local user name; `port` is the configured port or null; `identity` is
the resolved key path; `paired` is true when that key file exists. An invalid `spec.remote` exits 1 with the
`machine.yaml:<line>: <reason>` message; a wrong shape exits 2.

### `squad pair <name> [--json]`

Run on the device by its owner, before `devices add` on the server. `name` is 1 to 32 characters of `a-z`, `0-9` and
`-`. It makes an ed25519 key with `ssh-keygen -t ed25519 -N "" -C "" -f <identity>` at `spec.remote.identity` (default
`~/.config/squad/device_ed25519`) when no file is there, with the key at mode 0600 and a new folder at mode 0700. An
existing key is reused and never overwritten: the public half is read from `<identity>.pub`, or from `ssh-keygen -y`
when that file is gone, and a key that is not ed25519 exits 1. It needs no `spec.remote.host`. Output, one line to paste on the server:

```
squad devices add laptop ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA...
```

`--json`: `{"name": str, "publicKey": "ssh-ed25519 <base64>", "command": str}`, where `command` is the line above. Exit 1
with one line on stderr for a bad name, an agent caller (`squad: pair: only the owner pairs a device; an agent may
not`) or a failing `ssh-keygen`; 2 for a wrong shape. `pair` never forwards and never arrives through `remote-serve`.

## Not in v1

- **Moving a card between machines.** Squad runs on one Mac. A card, its worker record and its worktree live on the
  machine that started it; there is no command to hand one to another machine.
- **Plan usage limits.** Squad has no command that reports the account's usage (the 5-hour and 7-day windows). The
  only known source is Claude Code's status line input field `rate_limits`, with the 5-hour and 7-day windows, each
  `used_percentage` and `resets_at`; a status line script could save it to a file the app reads. Squad itself only
  knows that a card is "held by limit" from the queue entry's blocker (`projects[].queue[].blocker`, kind `limit`; the
  worker record carries `hold: "limit"`). Not verified
  here: the field's exact shape is Claude Code's, not squad's.

