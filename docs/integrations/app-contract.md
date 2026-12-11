# Integration: a desktop app

A desktop app reads squad's state and acts on it only through the `squad` CLI. It never writes squad's files: squad
guards them with `flock` and atomic renames ([ADR-0008](../adr/0008-state-is-files-with-flock.md)), and a second
writer would race the engine. The app may watch files for live changes; this file names which.

This file is the only contract an app is built against. A change to a command listed here updates this file in the
same pull request.

## Discover the commands

`squad commands --json` prints a JSON list. Each entry is
`{"name": str, "description": str, "argument_hint": str, "source": str}`. `source` is `project` or `user` for a
slash command from a skill or command folder, and `squad` for squad's own commands an app may call, in the order of
`crates/squad-cli/src/catalog.rs`.

## `squad now`

The lead's one-line "what I do right now" status.

```
squad now <project> [<text>...]
```

- `<project>`: an existing project name. `<text>`: the rest of the arguments, joined with one space.
- The text is trimmed, every run of whitespace (newlines and tabs too) becomes one space, and it is cut at 200
  characters. An empty text (or none) clears the line.
- Output (always JSON, one line): the stored line `{"text": "<string>", "at": "<UTC ISO time>"}`, or `null` after a clear.
- Exit codes: 0 done; 1 unknown or invalid project, or a write failed; 2 no project given.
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

## Update squad

`squad update [--check] [--json] [--source <git url>]` compares the installed commit (cargo's record in
`$CARGO_HOME/.crates2.json`) with the newest commit of the source and, unless `--check`, rebuilds with
`cargo install --git <source> --locked --force squad-cli` when they differ. cargo's output goes to stderr. `--json`
prints one object:

```json
{"source": "git@github.com:OWNER/squad.git", "installed": "<sha or null>", "latest": "<sha>", "current": true, "updated": true}
```

`installed` is null when squad was not installed from git. `current` says the binary on disk is now the newest.
Exit 0 on success, 1 when no source answers or the build fails, 2 on a bad flag.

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

`--<field>` is any field above (`--not-verified` or `--not_verified`). Values are one line.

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
    "cards": [{"key": "low", "path": "app/cards/low.md", "fields": {"title": "Low one", "effort": "low", "jira": "APP-7"}}],
    "queue": [{"project": "app", "key": "high", "priority": 5, "queued_at": "...", "blocker": {"kind": "", "text": ""}, "position": 1}],
    "threads": [{"thread": "t1", "title": "hello lead", "unread": 1, "...": "as the board's thread rows"}]
  }]
}
```

- `projects` holds every initialized project folder (a `SQUAD.md` or `squad.yaml`), by name.
- `cards` are the live cards only, without their bodies; read one card whole with `squad card show`.
- `queue` is in the order the tick starts cards; `position` counts from 1. A key missing from `now` means no line.
- Exit 0, or 1 when the state folder cannot be read.

After the first paint, the app follows file changes under `.claude/squad/` (paths per command in this file) and
re-runs `squad snapshot --json` when it needs a full refresh.

## Talk to the chief

The chief answers questions from squad's state and proposes messages to leads. It never messages a lead on its own:
an app shows each draft and sends it only when the owner says so.

### `squad chief ask <text> [--json]`

`<text>` is the question; several words are joined by one space. The command builds a read-only digest of squad,
runs one agent and stores the turn. The agent gets the digest in its prompt and no tools: `claude -p --permission-mode plan --tools "" --strict-mcp-config --mcp-config '{"mcpServers":{}}' --disable-slash-commands --setting-sources "" --no-session-persistence`, from an empty temporary folder (flags taken from `claude --help`; a real run was not made, only a stub). It can take a minute and is stopped after `spec.chief.timeoutSeconds` (default 300).

`--json` prints one object:

```json
{"answer": "app is idle; nothing waits on you.",
 "drafts": [{"id": "d1", "project": "app", "text": "Ship the export next."}],
 "turn": "t3"}
```

`answer` is a string, `drafts` a list (empty when none) of `{"id": str, "project": str, "text": str}` in the order the
agent proposed them, and `turn` the id of this question and answer. A reply that is not the agent's JSON becomes
`answer` with no drafts; a non-string `answer` becomes `(the agent's reply had no text answer)`. At most 5 drafts are kept, each cut at 2000 characters, the answer at 8000. A draft is left out unless its project has a `SQUAD.md` that names repos (a project `squad tell` can reach). The plain form drops terminal control characters; `--json` keeps the text as is. Without `--json` it prints the
answer, then each draft with the line to send it.

Exit codes: 0 ok; 1 the agent did not answer, squad could not store the turn, or a project named `chief` exists (message on stderr); 2 no question.
It writes no lead's inbox or thread.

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

### `squad chief memory [--forget <n> | --clear] [--json]`

Prints the chief's notes. `--forget <n>` drops line `n` (1-based), `--clear` drops all; both are owner only (agent: exit 1,
nothing written; unknown line: exit 1). `--json`: `{"memory": ["- 2026-12-11 text", ...]}`, oldest first, at most 60.

### `squad chief wake [--json]`

One heartbeat: the chief reviews squad against its goals and memory and answers only if something needs the owner. It
can take a minute. `--json`:

```json
{"version": 1, "turn": "t4", "kind": "wake", "answer": "app has waited 2 days.",
 "drafts": [{"id": "d3", "project": "app", "text": "Is the export blocked?"}],
 "remembered": ["- note text"], "quiet": false}
```

A quiet wake (empty answer, no usable draft) has `"turn": null`, `"answer": ""`, `"drafts": []`, `"quiet": true`
and stores no turn. `remembered` lists the note texts added. `ask --json` also returns `"kind": "ask"` and
`"remembered"`. Exit codes: 0 ok; 1 the agent failed or another wake runs. Heartbeats start on their own only when
machine.yaml `spec.chief.wakeMinutes` is 15 or more (default 0, off); an app can call `wake` itself instead.

### Files an app may watch

Under `.claude/squad/chief/`, read only:

- `conversation.jsonl`: one JSON object per turn, appended: `{"id": "t<n>", "ts": str, "question": str,
  "answer": str, "drafts": ["d<n>", ...], "kind": "ask"|"wake"}` (`kind` is missing on older lines).
- `goals.md`: the owner's goals, plain text, replaced whole.
- `memory.md`: one `- <date> <text>` line per note, at most 60, rewritten whole.
- `woke_at`: the time of the last heartbeat start, one ISO line.
- `turn.count`: the last turn number.
- `drafts/<id>.json`: one JSON object per draft, replaced whole by rename: `{"id", "project", "text", "created_at",
  "status": "draft"|"sent"|"unknown"}`, plus `sent_at` while sent and `error` when unknown.

A sent draft also shows as the new line in the lead's inbox (see `squad tell`).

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
  containing `_bot_`) and is not the signed-in `glab` user. GitLab project membership is not checked: the notes API
  does not give it, so a non-member who can comment on the merge request is counted. A note is resolved when GitLab
  says so.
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

