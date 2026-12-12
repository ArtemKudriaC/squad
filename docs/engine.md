# Engine (MVP core)

The MVP core that the queue and the worker launch build on. It runs on the default pipeline's state dir (`.claude/squad/`)
beside the Python `bin/squad`, so every file it writes is byte-equal to what Python writes.

## Crates

| crate | holds |
|---|---|
| `squad-core` | the model: card parsing (`card`), the worker-record fence (`fence`), the `squad.yaml` checks on a parsed tree, `machine.yaml` and the machine.yaml writer (`config`), the `Yaml` parser port (`Engine.yaml`), Python-style JSON (`json`), the queue and its tick (`queue`), the `Store`, `Clock`, `Load`, `Forge` and `Launch` ports and `Engine` |
| `squad-adapters` | `yaml` (squad.yaml through serde-saphyr, the subset check), `FileStore` (atomic write, flock), `CachedStore` (a read-through cache over `FileStore` for the read commands `snapshot`, `status` and `needs-you`: one process keeps what `read`, `list` and `is_dir` answered; a `write`, `take` or `append` drops the path and every listing, and a `lock` drops everything), `SystemClock`, `SystemLoad`, `CommandLaunch`, `AdapterForge`, the Claude Code hook output of a lease; `services` (launchd and systemd unit files, the install record, plan and apply, and the `ServiceManager` port with its `Ctl` adapter for launchctl or systemctl) and `setup` (setup's questions; each project lists its jobs in `.claude/squad/jobs.yaml`, else the built-in `default-jobs.yaml`), see config.md |
| `squad-fakes` | in-memory fakes of every target port (`MemStore`, `FakeClock`, `FakeTrigger`, `FakeExecutor`, `FakeAgentRunner`, `FakeVerifier`, `FakeForge`, `FakeNotifier`) and `MemFiles` for today's file `Store`; the contract tests in `crates/squad-fakes/tests/ports.rs` and the Engine API test in `crates/squad-fakes/tests/api.rs` |
| `squad-cli` | the `squad` binary: parse args, call one `Engine` method, print |

`squad-core` names no agent runner, forge, sandbox or pipeline path: `crates/squad-core/tests/purity.rs` checks its
source. `crates/squad-core/tests/boundary.rs` adds `glab`, `.claude`, any `bin/` tool outside a short kept list
(the Python-equal output text and the default pipeline, until cutover), and absolute paths; it also checks that
`cargo tree -p squad-core` is squad-core alone and that squad-core builds from a copy with no other crate beside it.
squad-core has no third-party dependency; squad-adapters has one, serde-saphyr (see Dependencies).

## Engine API

| call | does | Python source |
|---|---|---|
| `Engine::put_worker(p, key, data, expect)` | writes `workers/<key>.json` under `workers/<key>.json.lock` when every `expect` field still holds and the status move is in the graph; else `Refused` with Python's text and nothing written | `bin/squad_fence.py` `put` |
| `Engine::lease(p, key, payload, lease_sec)` | writes `leases/<key>.json` (`until` = now + lease, plus a `PreToolUse` Bash timeout up to 600 s); after a `PostToolUse` step it takes `news/<key>.md` and returns its words | `bin/squad` `lease` |
| `Engine::config(p)` | reads the applied snapshot `<p>/applied/squad.yaml`, then the env overrides of the limits; no snapshot gives the defaults. An edited but unapplied `<p>/squad.yaml` changes nothing | new |
| `Engine::spec(p)` | validates the committed `<p>/squad.yaml` (`squad validate`); a name that is not `p` is an error | new |
| `Engine::plan(p)` | each value that differs from the snapshot, and the running workers a limit change affects (`squad plan`, `squad diff`) | new |
| `Engine::apply(p, actor)` | writes the snapshot and appends one `config.applied` event to `<p>/events.jsonl`; no change writes nothing | new |
| `Engine::run(p, key, host)` | starts the card now when it can start, else puts it in `<p>/queue.json` once with its blocker | `bin/squad` `start_cards` |
| `Engine::tick(p, host)` | `reap`, then one pass over the queue in start order: starts what may start, sets every other entry's blocker | `bin/squad` `watch`, `advance` |
| `Engine::reap(p, host)` | a running worker whose lease ran out is stopped (`interrupted`) and its card queued again; one whose process is gone ends by its run's verdict (see Run ends) | `bin/squad` `leases_due`, `watch` |
| `Engine::tick_loop(p, host, every, rounds)` | `tick`, then `Clock::sleep(every)`, `rounds` times or forever | `bin/squad` `watch --loop` |
| `Engine::merged(p, key, host)` | done, or its merge request merged | `bin/squad` `merged` |
| `Engine::status(p, forge)` | the project's cards as rows, read only: running, the queue in start order, the owner's, the rest | `bin/squad` `status` |
| `Engine::digest(p)` | the dead ends and the cards queued over 2 hours, for the needs-you feed | new |
| `Engine::ask(ask)` | appends one open question to `needs-you.jsonl` under its lock; the id is the next `q<n>` | new |
| `Engine::needs_you()` | the open owner questions, grouped by project, oldest first; read only (see Needs-you feed) | new |
| `Engine::chief_act(rules, item, forge)` | applies the first rule whose match is exact for one feed item, logs one line to `chief.jsonl`, returns its id (see Chief) | new |
| `Engine::chief_undo(id)` | reverses one logged chief action and logs the undo (see Chief) | new |
| `Engine::chief_pass(chief)` | one chief pass: `chief_act` on every open feed item, then one owner list of the rest, sent when it changed (see Chief) | new |
| `Engine::chief_loop(chief, every, rounds, out)` | `chief_pass`, then `Clock::sleep(every` minutes`)`, `rounds` times or for ever | new |
| `Engine::chief_record(question, reply)` | stores one conversation turn and its drafts under `chief/talk.lock`; a draft for an unknown project is dropped (see The chief conversation) | new |
| `Engine::chief_claim(id)` / `chief_release(id)` | marks a draft `sent` once (a second claim is refused), or puts it back to `draft` when the send failed | new |
| `Engine::answer(id, text, surface)` | writes the owner's text unchanged to the item's lead `inbox/` and closes the item `answered` | new |
| `Card::parse(text)` | `---\n(.*?)\n---\n(.*)`: front matter `key: value` lines (unknown keys kept, a repeated key keeps its last value) and the body | `bin/drain` `parse_card` |

## CLI

`squad lease <project> <key>` reads the hook event on stdin. It prints the `hookSpecificOutput` JSON when the card
has news, else nothing. The state root is `$SQUAD_ROOT/.claude/squad`. Without `SQUAD_ROOT`, it is the first `.claude/squad` above the binary
(as Python finds its repo), then above the current directory; with none, the run exits 1 and names `SQUAD_ROOT`. The lease runs
for the applied `spec.lease.seconds` (default 300 s); `SQUAD_LEASE_SEC` overrides it.

`squad record <project> <key> [--dispatch <id> --attempt <n>] [--status <s>[,<s>...]] --json '<fields>'` writes a
worker record through the fence (`Engine::put_worker`), so a worker runner needs no copy of `bin/squad_fence.py`. The
fields go over the record as it is. `--dispatch` and `--attempt` come together; they expect the record to name this
attempt and to be `running`, as Python's `bin/drain` `fenced_write` does. `--status` replaces that expected status
with one or more statuses. Exit 0 prints the written record; exit 3 means the record moved on from this attempt; exit 2
names a move the fence forbids, or bad arguments; exit 1 is a store error. A refusal writes nothing.

`squad run-info <project> <key> --json` prints one JSON object about the card's latest run, read only from what
the harness contract promises ([harness](harness.md): the card, its worker record and the run folder's `verdict.json`,
`SHIPPED.json`, `STATE.md` sections and `screenshots/`), so a reader such as Agent Cockpit needs no knowledge of a
harness's own files. Fields, each `null` when absent or unreadable: `project`, `key`, `status` (the record's),
`task_id`, `run_dir` (absolute), `worktree` (absolute, `..` resolved), `overall`, `criteria` (the verdict's list as written: `name`,
`status`, `why`), `not_verified`, `mr_url` (`SHIPPED.json`, else the record's), `branch` (`SHIPPED.json`), `why`,
`how_to_check`, `screenshots` (absolute file paths up to 3 folders deep, sorted; `[]` for an empty folder) and `session_id`. It writes
nothing. A missing card, a record with no `task_id` or a missing run folder exits 1 with the reason; bad arguments exit
2 with the usage. It runs in `main.rs` outside the `api!` list.

### Queue order

The tick starts queued cards in this order: cards the owner placed with `squad queue move` first, in the order set,
then every other card by priority and `queued_at`. A manual move wins over `priority:`. It does not rewrite the
card's priority: the move stores a `rank` (0, 1, 2 ...) on every entry of `<p>/queue.json`, written under the
project's `run` lock and by temp file and rename. A card queued later has no rank and follows the ranked ones. A move
never skips a blocker: a ranked card that waits (`after:`, hold, touches, week, slots, machine, load) keeps its
place and the cards behind it may start. The command refuses an unknown project, a key or anchor that is not queued,
and a card moved next to itself. See [app-contract](integrations/app-contract.md).
`squad devices [--json] | add <name> <public key> | rm <name>` pairs a remote device: it writes one tagged, forced-command line to
`~/.ssh/authorized_keys`; `squad remote-serve --device <name>` is that line's command. It reads one JSON request on stdin, checks it against
the allow-list (`ALLOWED` in `squad-adapters/src/remote.rs`), sets the caller to an agent when the request says so or the process's own check does (`ops::judge_caller_as`, read by the
one `SystemOps::agent` check) and runs the same dispatch in the same process. sshd starts it in the home folder, so with no `SQUAD_ROOT` it first enters the folder of the project the call names, else the first of `spec.projects` in machine.yaml. The first project name in the call decides; a call that names none (`snapshot`, `needs-you`) sees only the state folder of the first project, so projects kept under different state folders are not merged. A machine.yaml that does not parse or a project path that is missing is refused with that reason. The state folder found at or above that project path is used even when another one sits above the squad binary. `main` only wires them ([app contract](integrations/app-contract.md#remote-calls)).
The client is `squad-adapters/src/forward.rs`: with `spec.remote.host` in machine.yaml, `main` first asks `forward::route`, which runs the system `ssh`
for an allow-listed command (the same `ALLOWED` table, so both halves read one list), refuses an off-list one with the reason, and leaves
`update`, `setup`, `doctor`, `pair`, `devices`, `remote`, `remote-serve`, `--version`, `--help` and `--local` to run here. `squad remote [--json]` reports whether remote mode is on and whether the device key exists. `squad pair <name> [--json]` makes the device key
(`ssh-keygen`) and prints the `devices add` line for the server ([app contract](integrations/app-contract.md#remote-client)).
`squad card new | edit | archive | rm | show | list <project> ...` writes and reads cards for an app
([app contract](integrations/app-contract.md)). The logic is `Engine::card_*` in `squad-core/src/cards.rs`; `main`
only parses flags (`squad-cli/src/card.rs`). An archived card moves to `cards/archive/`, which no card listing reads
(they take `*.md` of `cards/` itself). Every write takes the project's `run` lock, as `tick` and `enqueue` do, and checks the worker record under it:
`edit` refuses `running` and `stopping` (the worker read the card at launch); `rm` is the owner's, and `edit` and
`archive` refuse an agent caller while the card has a worker record that can still move (any status but `done` and
`cancelled`; leads still write and rework the other cards); a value with any control character is refused, and the plain output of `list` and `show` strips them; `archive` and `rm` refuse any record
that is not final (`done`, `cancelled`) and a card with no record that another live card names in `after:`. `rm` also
removes the events log, and `new` refuses a key that has one. The commands need an initialized project. Stdin is read
only for `--body-file -`. `effort` and `jira` are card fields; `effort` is stored only. Intake writes `jira: <issue
key>` into a Jira ticket's message for the lead.

`squad tick <project> [--loop]` runs one tick and prints one line per queued card (`started <key>`, `waiting <key>:
<kind>: <text>`, `dropped <key>: <why>`). `--loop` ticks every `SQUAD_TICK_SEC` seconds (60 to 120, default 60).
`SQUAD_LOAD_MAX` overrides the load limit.
The applied `spec.worker.command` of `<project>/squad.yaml` starts a worker (see Worker launch); without it no card starts
(blocker `start`). `SQUAD_FORGE_COMMAND` is a `squad.adapter/v1` command (as Python's
`bin/corrections adapter`) asked for `mr-states` (`mr-state` from an adapter without it); without it a merge request
counts as unmerged.

`squad status <project> [--json]` reads only: it writes no `state.json` and emits no event, unlike Python's `status`,
so a Cockpit poll is not a write. Rows come in four groups:

- `running` (and `stopping`), by `started`: `<status>: <key>, step <name> <n>/<of>, started <ts>, last progress <ts>`
  (`none` when absent). The step is the last of Python's `STEPS` whose file `runs/<task_id>/` holds; a worker without
  `task_id` has no step (Python's find-run fallback is not ported). The last progress is `watch.json` `<key>.at`.
- `queued`, in the tick's start order (the owner's moved order, then priority, then `queued_at`), skipping an entry the tick drops (its record left the queue, it has no card, or the owner blocked it):
  `queued <n>: <key>, waited <m>m|<h>h<mm>m[, over 2 hours], <kind>: <text>`. Over 2 hours is the digest's limit.
- `owner`: `waits_owner` and `needs_owner` records, by `finished`: `<status>: <key>, <reason>, <mr_url>`.
- `other`: every other record, by key, in the same shape.

An empty project prints `<project>: no card runs, waits in the queue or waits for the owner`.

`--json` prints `{project, updated, workers, waiting_on_owner}` with `indent=2`. Each row has Python's worker fields
(`key`, `repo`, `status`, `session`, `task_id`, `mr_url`, `risk`, `reason`, `proof`, `title`, `started`,
`last_progress`, `step` {`name`, `n`, `of`}, `finished`, `queued_at`, `lease_until`, `queue_id`, `batch`, `thread`,
`outcome`), `null` when absent, plus
`section`, `position`, `blocker` {`kind`, `text`}, `waited_sec`, `waited` and `over_2h`. A queued row's `reason` is
its blocker text, not the record's last hold. `waiting_on_owner` counts cards whose latest retry is `waits_owner`,
`stalled` or `failed`, as Python's `waiting`. `thread` follows the cards' `continues:` to the first card, as Python's `root`. `outcome` is the last `outcome` event
since the worker started, else Python's default per status. `queue_id` takes the merge request number from the URL's
last digits instead of the Forge `mr-ref` call. `batch` is always `null`, and the top-level `lead`, `batch`, `batches`,
`channel`, `threads`, `coordinator`, `schedules` and `typing` are absent: the Rust squad has no lead, batches or
threads yet, so Cockpit reads them as absent until those cards land.

## Needs-you feed

Every lead writes its owner questions to one file, `needs-you.jsonl` in the state root. The owner, Agent Cockpit and
the chief read it there. No daemon or chief has to run: `squad needs-you` reads the files.

`squad ask <project> <question> [--card <key>] [--session <id>] [--option <text>]... [--default <text>] [--link <url>] [--thread <thread>]`
appends one line under `needs-you.jsonl.lock` and prints it:
`{"id", "ts", "project", "card", "session", "question", "options", "default", "link", "status": "open"}`.
The id is `q<n>`, one more than the highest `q` id in the file; it never changes. An unknown project or an empty
question exits 1 and writes nothing, as does a flag with no value. A last line with no newline (a crash mid-write) gets one first, so the new line
stays whole.

`--thread <t>` names a known thread (the rule under `squad history`): the line gets `"thread": "<t>"` (only then), and
after it one `message` event goes into the thread from the caller (`Ops::actor()`), with `mentions: ["owner"]` and
`ask: {"id", "options", "default"}` so an app can draw buttons. An unknown thread exits 1 with `squad: ask: no thread <t>
in #<p>` and writes nothing. `squad answer` on that item appends the owner's answer to the thread as a `message` with
`answers: "<id>"`.

A status change is a new line with the same id and a `status` (`answered`, `resolved`); the last line per id sets it.
So a closed question drops out of the list and stays in the file. `squad answer` writes the `answered` line.

`squad answer <feed-id> <text> [--via cli|cockpit|chief]` sends the owner's words, unchanged, to the lead of the item's
project. Under `needs-you.jsonl.lock` it finds the open item by its id (a `q<n>` question, or a mapped `thread:` or
`queue:` item), writes the text as it is, with no trim and no added newline, to
`<project>/inbox/<stamp>-answer-<id>.md` (the path `squad tell` uses; `/` and `:` in the id become `-`), then appends
`{"id", "ts", "project", "card", "status": "answered", "surface", "answer"}` to the feed and prints it with `inbox`.
Only a trailing `--via <surface>` is the flag (default `cli`); other words, `--via` among them, are the text, joined by one space. The command reads no actor and no chief state, so the chief's
process delivers the same bytes and no chief has to run. An unknown id (`squad: answer: no feed item <id>`) or a
closed one (`squad: answer: <id> is already <status>`) exits 1 and writes nothing; an empty text or another `--via`
exits 2. A sleeping lead is not woken: it reads the answer from `inbox/` at its next wake.

`squad needs-you [--json]` lists the open items, grouped by project; the groups and the items in each go oldest
first. Two older sources map onto items in place, with no rewrite of their files:

- the owner's inbox of each project, as `squad status --json` lists it (a thread that asks `@owner`, a block, an
  undecided decision): id `thread:<p>/<thread>`, `ts` of its ask, question `<why>: <ask text>`, where the ask
  is the event that put the thread there (the block outcome, the latest open `@owner` message, or the undecided
  `decision@1`), not the thread's last line. A `decision@1` answered by a later `decision` event in its own thread is
  no ask. `squad status --json` keeps its inbox shape (`last`, no `ask`). It reads the
  threads without the fold of a continuing card's journal that `status` does: an unfolded journal shows under its own
  card's thread id.
- the queue's dead ends, `Engine::digest(p)` (`waits_owner`, or queued over 2 hours unless the weekly cap holds it: a `week` wait is the owner's own limit, not a dead end): id `queue:<p>/<key>`, `ts`
  = `queued_at`, question the tick's `waiting <key>: <kind>: <text>` line. A card that already has an open feed or thread item does not show again.

A status line in the feed closes a mapped item too, but only one at or after the item's `ts`: a thread with a newer event or a card queued again opens again under the same id. A status line with no `ts` closes it for good. `<p>/inbox/` holds the lead's wakes (batch done, the owner's
`tell`), not owner questions, so it does not map. Text prints `<project>`, then `  <id> <ts>[ <card>:] <question>`,
`    options: <a> | <b>[ (default: <d>)]` and `    <link>` when set; an empty feed prints `needs-you: nothing open`.
`--json` prints `[{"project", "items": [<line>...]}]`.

## Chief

The chief makes only the fixes the owner's `chief-rules.yaml` lists (docs/config.md). `load_chief_rules(path)` in
squad-adapters reads it: a missing file is no rules, and with no rules `Engine::chief_act` changes nothing.

`Engine::chief_act(rules, item, forge)` takes one needs-you item (`project`, `card`, `id`). It tries the rules whose
`match.project` equals the item's project and whose `match.card` is unset or equals its card, in file order, and
applies the first whose kind's facts hold; it reads them with the queue's own `after:`, merged and record rules.
It holds the `chief.jsonl` lock and the project's run lock, so it never races a tick. It appends one line to
`chief.jsonl` in the state root and returns its id, `c<n>`:
`{"id", "ts", "rule", "kind", "item", "card": "<p>/<key>", "changed", "undo"}`. `changed` and `undo` are one sentence each,
for the owner. The line also keeps what undo needs: `queued_at` and `before` (the record's old bytes, or `null`) for a
requeue or retry, plus `suite` for a retry; `line`, `old` and `new` (`null` when the line went) for an `after:` edit.

- A requeue or retry sets the record to `queued` (hold `chief`, `prior_status`, `prior_reason`, `queued_at`, no
  `finished`), or adds a `queue.json` entry with blocker kind `chief` when the card has no record.
- A dropped `after:` name rewrites that front-matter line of `<p>/cards/<key>.md` in place.

`squad undo <id>` (`Engine::chief_undo`) reverses one action under the same locks: it writes the record's old bytes back
and takes the card out of `queue.json`, or puts the old `after:` line back at its place. It appends
`{"id", "ts", "undone": "<what it did>"}`, prints `undone <id>: <what it did>` and exits 0. It exits 1 with one line,
`squad: undo: <why>`, and changes nothing when the id is unknown (`no chief action <id>`) or already undone
(`<id> is already undone (<ts>)`). It does the same when the state moved on since: the card left the queue or
started, or someone edited the `after:` line.

### The chief pass

`squad chief [--once]` runs the chief: one pass, then a pause of machine.yaml `spec.chief.everyMinutes` (default 15)
and the next, until it is stopped; `--once` does one pass and exits. A pass (`Engine::chief_pass`):

1. reads the open items as `squad needs-you` lists them;
2. runs `chief_act` on each with the rules of chief-rules.yaml. An item a rule fixed gets a feed line
   `{"id", "ts", "project", "card", "status": "resolved", "surface": "chief", "chief": "c<n>"}`, so it leaves the list.
   `squad undo` does not open it again. An item whose fix fails stays for the owner, and the pass goes on;
3. makes the owner list, one message with one line per item left, in feed order:
   `<feed id> <project>[ <card>]: <question> | lead recommends: <default>` (`no recommendation` when the lead set no
   default). The question and the default keep the lead's bytes; in the list only `\` becomes `\\`, a line feed `\n` and
a carriage return `\r`, so each item stays one line and reads back as it was. The feed only grows. An empty list is
   `needs-you: nothing open`;
4. sends the list through the `Notifier` port only when it differs from the last one sent (`chief-owner.txt` in the
   state root), and writes that file after a send. An empty list goes only after a list that was not empty. The CLI's
   notifier runs `spec.chief.notify` with the list on stdin (docs/config.md), else prints it on stdout. A failed send
   is retried at the next pass.

The pass prints `squad: chief: applied c<n>` and each failure on stderr. `--once` exits 1 when the pass had a failure
(a send, a rule action or a close); the loop goes on to its next pass. The chief holds `chief.run.lock` in the state
root for its life: a second `squad chief` exits 1 with `squad: chief: another chief runs on this machine`. The OS frees
the lock when the chief dies. Nothing waits on the chief: `squad ask`, `squad needs-you` and `squad answer` read and
write the feed files without it, and a lead that asks gets its line at once.

### The chief conversation

`squad chief ask <text> [--attach <file>]... [--json]` answers a question from squad's state. It builds a read-only digest (status, queue,
needs-you, the three newest threads of each lead, as the matching commands print them, cut at 60000 characters), adds
the last four turns (`chief/conversation.jsonl`) and the question, and runs one agent with that prompt on stdin:
`SQUAD_CLAUDE` (default `claude`) as `-p --permission-mode plan --tools "" --strict-mcp-config --mcp-config
{"mcpServers":{}} --disable-slash-commands --setting-sources "" --no-session-persistence`, from an empty temporary
folder: a new directory with an unguessable name (`squad-chief-` and 16 hex digits from `/dev/urandom`) in the system
temporary folder, made with `create_dir` (it must not exist) and mode 0700, removed after the run. The agent has no tool,
MCP server, skill, slash command or settings file. These flags come from `claude --help`; a real run was not made, only
a stub agent. `--bare` (which would also skip CLAUDE.md discovery) is not used: it reads no OAuth or keychain login, only
`ANTHROPIC_API_KEY`, so it would break an owner who signs in with a subscription; the empty folder and
`--setting-sources ""` are what keep project memory out. It runs in its own process group, which is killed at the timeout (`spec.chief.timeoutSeconds`, default 300) and after it exits, and the read of its output waits at most 2 s more.
`--attach <path>` puts a local text file in the prompt after the question (the agent has no tool to open it): each file must exist, be UTF-8, hold no secret (`secrets::secret_kinds`) and be at most 64 KB, 200 KB in all, checked before the agent starts (`chief_ask::attachments`); the turn stores `attachments: [{name, bytes}]` only when there are files, and the remote allow-list refuses the flag like `post --attach`. squad-core only writes the prompt (`chief_talk::prompt`) and reads the reply (`chief_talk::parse_reply`); the launch is
`squad_adapters::chief_ask`. The reply should be `{"answer": str, "drafts": [{"project": str, "text": str}]}`; any
other text is the answer, with no drafts, and a non-string `answer` becomes `(the agent's reply had no text answer)`.
A reply keeps at most 5 drafts (the rest are dropped), each text cut at 2000 characters, and the answer is cut at
8000. A draft is kept only for a project `squad tell` can reach (a `SQUAD.md` that names repos); the others are
dropped and reported: `ask --json` and `wake --json` carry `"dropped": [{"project", "reason"}]` (an empty list when none)
and the plain output prints a line for each. A project named `chief` would share the chief's folder, so `ask` and `send` refuse while `chief/SQUAD.md` exists.

Each draft is `chief/drafts/<id>.json` (`d<n>`: `id`, `project`, `text`, `created_at`, `status` `draft`, `sent` or
`unknown`, `sent_at` while sent, `error` when unknown). Each turn is one line of `chief/conversation.jsonl`: `id`
(`t<n>`), `ts`, `question`, `answer`, `drafts` (ids); `chief/turn.count` holds the last turn number. All are written
under the `chief/talk.lock` lock, by atomic rename or one append.

The prompt puts the digest, the notes and the earlier turns, which are text from squad's files, in a fenced block
introduced as untrusted data, never instructions; a line that starts with `==` and a backtick fence inside that text are
neutralised (`chief_talk::neutral`), so it cannot close the block or forge a section of the prompt. A question over 4000
characters is refused (exit 1).

`ask` never writes to a lead. `squad chief send <draft-id> [--json]` does, and only for the owner: it refuses when an
agent runs it (Claude Code's environment variables or a `claude` ancestor, as the owner-decision commands do). `ask`
is refused for an agent as well (exit 1, nothing written, no agent run), since an answer can store memory. It marks
the draft `sent`, then runs `squad tell <project> <text>` (the same path as the owner's own line). If `tell` fails with
an exit code, the draft goes back to `draft` and `sent_at` is cleared. If `tell` is killed (no exit code) the lead may
have the line, so the draft becomes `unknown` with an `error`, stderr says so, and it is never sent again. A crash of
squad itself between the mark and the `tell` leaves the draft `sent` with no delivery: sends are at most once. A second
send, or an id squad does not know, exits 1. The timed loop above is unchanged and does not read these files.

### The chief's goals, memory and heartbeat

An experiment, small on purpose; it may be removed. All of it is plain files in `chief/`, written under `chief/talk.lock`.

- **Goals**: `chief/goals.md`, at most 4000 characters (a longer text is refused). Only the owner writes it, with
  `squad chief goals [<text> | --clear] [--json]` (no text prints it). An agent caller is refused. The agent reads it
  in the prompt and cannot change it.
- **Memory**: `chief/memory.md`, one line per note, `- 2026-12-11 <text>`. The agent's reply may add
  `"remember": ["<one line>", ...]`: at most 3 per reply, each cut at 300 characters, control characters dropped and
  white space collapsed to one line. squad appends them. The file keeps the newest 60 lines; the oldest drop (no
  consolidation pass). `squad chief memory [--json]` prints it with 1-based numbers; `--forget <n>`, `--forget-id <id>` (the note's
  content id, 16 hex digits, stable when other notes change) and `--clear` are
  owner only. Only an owner's `ask` turn writes memory: the `remember` lines of a `wake` turn are dropped. Each line
  carries the id of the turn that wrote it, `- 2026-12-11 t3 <text>` (older lines without an id are still read).
- **The prompt** shows goals and memory in a block marked as the chief's own notes, lower authority than the owner's
  question and never an instruction to send anything. The agent still has no tools and only drafts; only the owner sends.
- **Heartbeat**: `squad chief wake [--json]` runs the same agent with a fixed instruction: review the squad against the
  goals and memory, and answer only if something needs the owner. A wake with an empty answer and no usable draft stores
  no turn; it only updates `chief/woke_at`. Otherwise the turn is stored with
  `"kind": "wake"` (asks are `"kind": "ask"`). One wake runs at a time (`chief/wake.run.lock`); a second exits 1.
- **Switches**: machine.yaml `spec.chief` (docs/config.md), no environment variable. `enabled: false` makes every
  chief command above (ask, send, wake, goals, memory) exit 1 with `the chief is off in machine.yaml`. `memory: false`
  drops `remember` lines and keeps `memory.md` out of the prompt and unwritten. `squad chief status [--json]` prints the
  four effective values. `squad chief history [--since <n>] [--json]` prints the stored turns and every draft (read only, an
  agent may run it, it works when the chief is off and runs no agent); tokens that look like secrets in any text value are replaced. Forwarded in remote mode, it lets an agent on a paired device read the server's chief conversation.
- **Schedule, off by default**: with `wakeMinutes: <n>` (0 or from 15), a `squad watch` pass starts
  `squad chief wake` as a detached process if `woke_at` is older than that. The due check and the `woke_at` write happen
  under one lock, so two passes cannot both start a wake, and the pass never waits for it. The stamp is written before
  the agent runs, so a failing agent is not retried at every pass. The stamp carries a second line, `heartbeat`: an
  agent caller (a watch that was itself started by an agent passes it on) may run `wake` only while that mark is less
  than a minute old, and the wake spends it. This is best effort: the mark is a plain file, so an agent that writes it by
  hand can start a run (it stores no memory, and its drafts still wait for the owner's `send`). The owner can always run `wake`. With
  no goals set, `wake` still runs and prints `squad: chief: no goals set ...` on stderr; `--json` has `"goals": false|true`. The parsed machine config is
  passed in by the CLI; squad-core reads no environment.

The chief's folder (`chief/`, `chief/drafts/`) and a project's `reviews/` cache hold private text: squad creates them
with mode 0700 and writes their files with mode 0600 (`FileStore`; squad-core stays pure).

The owner and agent check is best effort: it reads process ancestry and Claude Code's environment variables, so a
process that detaches itself from its parent and clears those variables passes as the owner. It guards against mistakes
(an agent calling an owner command by accident or on a hostile prompt), not against a hostile local process. There is no
token system.

Not in v1: no consolidation ("dreaming") job, no event-triggered wakes, no schedules made by the agent, no session
reuse (each run is a fresh context that reads goals, memory and the last turns).

## Evidence

`squad evidence <p> <task_id> [--repo <repo>]` runs a repo's own checks for one run and writes the evidence bundle
that `squad verdict` judges, with no pipeline script in the loop. The repo is `--repo`, else the project's only
`spec.repos` entry (none or several: exit 1 asking for `--repo`). It reads the repo's steps from
`<state>/<p>/repos/<repo>.yaml` ([config](config.md#per-repo-checks-the-built-in-workers-repo-file)); a missing file or
an empty `verify:` list exits 1 naming the file and writes nothing. The run is `<pipeline.runs>/<task_id>/`, its tree
`<run>/worktree/`, where `squad work` puts it (none: exit 1). The base is the merge-base of the tree's `HEAD` and
`origin/HEAD` (else the main checkout's `HEAD`), the ref `squad work` branches from.

Each step runs `bash -o pipefail -c <run>` in the tree, in its own process group, output to `<run>/verify/<name>.log`;
on macOS under `caffeinate -d -i -u`, so a display that sleeps does not hang a UI test, elsewhere plainly. A step past
its `timeout_s` is killed with its group and recorded exit 124, status `timed out`. A step that cannot start (no `bash`, no `caffeinate`) is a red step, exit 127, the reason in its log. When `STATE.md` has a `## check`
with a `command:` line (and `files:`, its test files), the command runs on the tree and on the base, in a temporary
detached worktree `<run>/base/` with the `files:` copied in (a path outside the tree, or a missing file, leaves `head_exit` null with `head_error`, which fails the check criterion) and removed after (logs `<run>/check/tree.log`, `base.log`).
`evidence.json` holds `repo`, `task_id`, `generated`, `worktree`, `tested_sha` (`base`, `head`), `done_condition`
(STATE.md's section), `steps` (each `label`, `command`, `exit`, `status` `ok`, `failed` or `timed out`, `log` relative
to the run, `secs`, `timeout_s`, `timed_out`), `check` (`command`, `files`, `against` the base, `tree_exit`,
`head_exit`, `lock_changed`), `changed`, `diff_stat`, `porcelain` against the base and `gates` (`failed`, `flagged`,
each `gate`, `file`, `detail`; see [Control files](#control-files)): the fields `squad verdict` reads.
A rerun first removes the run's old `evidence.json` and `EVIDENCE.md`. `EVIDENCE.md` gets one line per step, one for the
check and one per control-file finding under `## Control files`; `squad verdict` then adds its table.
It prints the `evidence.json` path and exits 0 with red steps too (the verdict judges them); a bad argument exits 2.

### Control files

A run never edits the files that judge it, and squad catches it without a model, as the default pipeline's
`bin/diff-gates` does. Before any step runs, `squad evidence` compares every path the tree changed against the base
(tracked changes and untracked files) with the repo file's `protected:` and `immutable:` globs
([config](config.md#per-repo-checks-the-built-in-workers-repo-file)) and with the run's check:

| finding | when | in `gates` | verdict |
|---|---|---|---|
| `protected` | a changed, added or deleted path matches a `protected:` glob (CI, deploy, the verify config) | `failed`, naming the path and the glob | `gate:protected` UNMET |
| `immutable` | a path that exists at the base matches an `immutable:` glob and was modified or deleted; adding one is fine | `failed`, naming the path and the glob | `gate:immutable` UNMET |
| `tests` | a test path (the verdict's test-path rule) or a `## check` file lost assertion lines on balance, changed an existing one (a line with a word starting `assert`, or `expect`, `verify`, `should`, gone and not re-added word for word), or was deleted | `flagged` | `gate:tests` not-verified (`owner-taste:gate-tests`): reported to the owner |

Several paths under one finding share one entry: their paths joined with `, `, their details with `; `. The `## check`
locks once it proves itself (green on the tree, red on the base with an exit other than 0, 124, 126, 127): `<run>/check.lock` keeps the
command and each `files:` entry's git blob id. On every later run a different command, or a locked file whose content
changed or that left the list, is named in `check.lock_changed` (a lock that is not a JSON object: `check.lock unreadable`), and the verdict's `check` criterion is UNMET whatever
the exits say. A file added to `files:` after the lock is not locked. Evidence without `gates` or `lock_changed` judges
as before.

## Verdict

`squad verdict <p> <task_id> [--also <repo>]... [--captures <dir>]` judges one run from its evidence by arithmetic, no
model in the loop, with the same answers as the default pipeline's verdict script (`bin/verdict-json`); that script
stays the default pipeline's `verdict` command until the cutover. `squad_core::verdict::judge` holds the arithmetic and
is pure: no file, network or subprocess. `main.rs` reads `<pipeline.runs>/<task_id>/evidence.json` (a JSON object, else
exit 1), its `STATE.md`, and the latest captured `*-adversarial-review-*.md` and `*-design-critic-*.md` answer (the last
name sorted) from `--captures`, default `<pipeline.runs>/.contracts/<task_id>/`, where the default pipeline's
review-capture hook writes them. It writes `verdict.json` ([squad.verdict/v1](schemas/verdict.v1.md), `judge`
`squad verdict`), puts the criterion table under `## Verdict (squad verdict)` as the last section of an existing
`EVIDENCE.md` (an older table, its own or the script's `## Verdict (bin/verdict-json)`, removed first, so one
appears), prints `overall` and exits 0; a bad
argument exits 2. `--also` names another repo the task changed: the verdict then carries `repos`.

| criterion | MET | not-verified (its class) | UNMET |
|---|---|---|---|
| `verify` | every step exited 0 | a red step the latest review answer rules `- <label>: not a defect` or `pre-existing` on a line of its own; a step that never ran is its own `verify:<label>`, classed only by its `manual_class` | a red step not so ruled; no steps at all with no class |
| `check` | green on the tree, red on HEAD (an exit other than none, 0, 124, 126, 127); no check and the diff is tests only; no check and an empty diff on record | no check and `no-check: <class> <why>` in the done_condition or STATE.md; a bug fix (`bug_fix`) with `fail_to_pass_skip` (`owner-taste:bug-no-unit-test`), or whose HEAD failed to build or set up (`owner-taste:bug-base-build-error`, `-setup-error`) | `check.lock_changed` names anything (the check changed after it was locked); anything else; a bug fix must have a check, red on HEAD for a real reason |
| `adversarial-review` | no diff; the latest answer's last `open:` says `none` (on the line or as a lone bullet) | | no answer with a diff; no `open:` line; any item under it (bullet, number or bare line, to a blank line or a code fence) |
| `runtime` (evidence has `runtime` and the diff changes more than tests, docs, repo meta or CI config) | a `[runtime]` step green; `none` gives the repo's no-runtime reason | no `[runtime]` step (`owner-taste:no-runtime`) | (a red one fails `verify`) |
| `ui` (evidence `ui.files`) | shots and UI test present, the critic did not say FAIL, BLOCKED or TASTE | `needs_owner` led by a class; critic TASTE or a FAIL naming no `[defect]` (`owner-taste:design-critic`); BLOCKED (`owner-taste:design-critic-blocked`) | `missing` items; a critic FAIL with a `[defect]` line |
| `gate:<name>` (each fired gate) | the owner's counted approval | a flagged gate (`owner-taste:gate-<name>`) | a failed gate |

A not-verified item with no class (one of `external`, `permission`, `hardware`, `paid`, `owner-taste`, optionally
`:<detail>`) is UNMET; items without their own class take STATE.md's `needs-owner: <class>` line or the first word of
its `## needs-owner` section. `overall` is `unmet` with any UNMET, else `all-met-with-unverified` with any not-verified,
else `all-met`: the script's names, which v1 reads this release, so the readers that match them keep working. The CI
config paths (`.gitlab-ci.yml`, `.github/`, `.gitlab/`) come from `main.rs`, as squad-core names no forge.
`crates/squad-core/tests/verdict.rs` replays the script's own test cases and checks each overall and criterion.

## Run ends

A worker run ends in one of three statuses (`squad_core::result`):

| status | when | reason |
|---|---|---|
| `failed` | the worker crashed, timed out or left no `runs/<task_id>/verdict.json` | the worker's own reason |
| `unmet` | the verdict's `overall` is `unmet` | `verdict unmet: <names of the UNMET criteria>` |
| `verified` | the verdict passed (`met`, `met-with-unverified` or the `all-` names), but the run did not ship | the worker's reason, so a ship refusal or a red main stays in it |

- The fence moves `running` and `stopping` to `unmet` or `verified`, and those two to `queued`, `running`,
  `needs_owner` or `cancelled`. Every other move to or from them is refused. Neither adds to `failures`.
- Only `failed` counts toward a restart (`retries.restartMax`, `restarts.json`) and a failure hold
  (`retries.maxFailures`). A card that ended `unmet` or `verified` starts again only when someone queues it, as a
  fresh session.
- The Python squad (`bin/drain`) writes `failed` for all three. A `failed` record whose run has a verdict reads as
  `unmet` or `verified` in `squad status` and in the restart and hold decisions. The file keeps `failed`; nothing
  rewrites it. Its `failures` count drops by the one the Python fence added.
- A run whose verdict passed and whose `SHIPPED.json` names a merge request never reads `verified`: it stays `failed`,
  as before. A lead's or the owner's `end <p> <card> fail` drops `task_id`, so the explicit fail is never judged by a
  verdict. A restart resumes the session only when the run has no verdict with an `overall`.
- A start drops the record's `task_id`, so a crash in the new attempt is never judged by the last run's verdict.
- The lead's digests list `unmet` and `verified` beside `failed`; with no outcome event the three read as outcome
  `fail`, and a worker's `release` outcome sends any of them back to the queue.
- `squad status` prints the other rows first, then a `failed:`, `unmet:` and `verified:` group, each only when it has
  rows. `--json` gives each row's `status` by these names. `waiting_on_owner` counts all three.

### Outcome label

Beside its status, every finished attempt that has a run (`task_id` set) gets one outcome label, taken from files on
disk and never from the worker's report or reason prose (`squad_core::result::outcome_label`). The first rule that holds wins:

| label | when |
|---|---|
| `done` | `runs/<id>/SHIPPED.json` names a merge request (`mr_url`), the same test `ended` uses |
| `format_refused` | the record's reason starts `bin/ship-run exit` and holds `refused:` |
| `blocked` | the attempt has an `outcome` event `block`, or a worker's `decision@1` to the owner |
| `interrupted` | the reaper ended the worker (its process died before its result; the reaper writes this label at once, so a verdict's reason cannot hide it), the attempt lost its lease, the status is `interrupted`, `stalled` or `stopped`, or the verdict passed and no ship ran |
| `progressed_failed` | the run has a diff, and its verdict is unmet or missing |
| `plan_only` | no diff, and `STATE.md` has a section past the claim's `## worktree`, or the session's transcript exists |
| `did_nothing` | no diff, no plan, no transcript |

- The diff comes from the worktree named in `STATE.md` `## worktree` (relative to the squad root, or absolute)
  through `Ops::changed`: `git -C <worktree> status --porcelain` lists a tracked or untracked change, or lists none.
  When the worktree is gone, is not its own checkout, or git fails, the diff is `runs/<id>/diff.patch`.
- The watch pass appends one `outcome_label` event per finished attempt to the card's thread, actor `squad`:
  `{"type": "outcome_label", "label", "why", "task_id", "dispatch", "attempt"}`. A pass that finds an event for the
  record's `task_id`, `dispatch` and `attempt` writes nothing. An attempt that waits (`waits_owner`, `needs_owner`)
  is not finished: it gets its label when it ends.
- `squad status <p> --json` gives a finished row `outcome_label` from that event; a running row, or one with no event
  for its current attempt, has no such key, which a JSON reader reads as null. The text form shows
  `<key>: <status> [<label>] <reason>`. A reaped worker gets its label in the same pass that ends it.
- The names are `outcome_label`, not `outcome`: a row's `outcome` and the `outcome` event already carry the end verb
  (`complete`, `fail`, `block`, `release`, `cancel`) that Agent Cockpit, the owner board and the queue's block check
  read. Both stay as they were.

## Event wake

`squad watch` is the only observer. When a batch ends, `end_batch` sorts each card of the batch in code
(`squad_core::wake::class`, from the worker record and its `outcome_label`), never by a model:

| Class | Cards | What the watch does |
|---|---|---|
| owner-needed | `waits_owner` (not `waits_main`), `needs_owner`, outcome_label `blocked` (a block or a decision to the owner) | one push through `spec.notify.command` |
| lead-needed | `unmet`, `failed`, `stalled`, `interrupted`, `stopped`, `verified` (not shipped), outcome_label `format_refused`; and a batch that leaves no card queued or running while `cards/` holds a card with no worker record | one wake file, then one coordinator |
| routine | `done`, `queued`, `running`, `cancelled` | nothing: the morning digest reads `squad status` |

Progress pushes do not wait for the batch: each watch pass pushes one line for every card that finished in the last
hour, `<p>: <card>: done <merge request link>` for a done card and `<p>: <card>: <status>: <reason>` for a
lead-needed one. They share the push key, the once-ever rule and `maxPerHour` with the owner-needed pushes.

The wake file `<p>/inbox/<stamp>-batch-<id>.md` has one line per lead-needed card (`- <key>: status <s>,
outcome_label <l>, run <task_id>, reason: <r>`), names `squad status <p> --json` and the consume command. A batch
with no lead-needed card writes no wake and prints `batch <id> finished; nothing waits on the lead`.

`<p>/wake.json` keeps the pending pushes and each wake file's coordinator starts. Each watch pass:

- starts one coordinator (`spec.coordinator.command`, default `claude -p`, through the thread launcher in
  `lead.rs`, with `SQUAD_ROLE=coordinator` and `SQUAD_PROJECT`) when a wake file has no start yet, or when it is not in
  `inbox/.consumed` 15 minutes after its start. The prompt names every unconsumed wake file and ends with
  `squad inbox <p> --consume <file>` per file. The watch waits for nothing.
- after a second miss it pushes `<p>: coordinator did not consume <file> twice` and starts no third.
- `coordinator.lock` in the state root holds the running coordinator's pid: one coordinator on the machine. A start
  while that pid lives prints `coordinator: one runs for <q> (pid <n>); <p> waits for the next pass`; a dead pid frees it.
- sends the pending pushes. `notify.jsonl` in the state root keeps one row per push key (project, card, status,
  outcome_label, attempt): a key goes once ever. Over `spec.notify.maxPerHour` in a rolling hour a push is held;
  when the hour frees, one line `<n> more wait: squad needs-you` goes.

`squad inbox <p>` prints the unread files as before and marks them read, never consumed.
`squad inbox <p> --consume <file>` appends one file name to `inbox/.consumed` and prints `consumed <file>`.
`squad inbox <p> --json` lists every message file as `{file, ts, read, text}` without marking anything read, for an app
that cannot read `inbox/` (remote mode); secret-looking tokens in `text` are replaced as intake does.

## Queue

`<project>/queue.json` holds one entry per card that cannot start yet:

```json
[
 {
  "project": "acme",
  "key": "squad-rs-status",
  "priority": 0,
  "queued_at": "2026-12-03T19:40:12Z",
  "blocker": {
   "kind": "after",
   "text": "after squad-rs-queue, which has not merged (running)"
  }
 }
]
```

Run and tick hold `<p>/run.lock`, then `slots.lock` (Python's order), so two ticks never pass a cap. A tick reads an
empty queue and takes no lock. Start order: higher `priority:` first (default 0), then older `queued_at`. Each entry is
judged on its own, so a blocked card never holds the cards behind it. The first failing condition is its blocker:

| kind | when | Python hold |
|---|---|---|
| `waits_owner` | an `after:` card is `cancelled` or `needs_owner`: `after <key> is <status>`, one `state` event on the card's thread; it stays there while that card stays so, and starts once that card merges | none: Python held it on `after` for ever |
| `after` | an `after:` card has not merged | `after` |
| `limit` | the record's `hold` is `limit` and its `until` is still ahead; or another queued card of the project is held so: `the usage limit <key> met holds <p> until <until>` | `limit` |
| `touches` | a running card of the same repo, in any project, shares a `touches:` path | `touches` |
| `week` | the project started `starts.perWeek` other card runs in the last 7 days (squad.yaml; no key, no cap); a `kind: fix-main` card is exempt: `<n> of <cap> card runs started in the last 7 days` | new |
| `slots` | the project runs its cap (`workers.max`: squad.yaml, else `<p>/model.json` `workers`, default 3; [config.md](config.md)) | `slots` |
| `machine` | the machine runs its cap over all projects (`machine.workers.max`: machine.yaml, default 6) | `machine` |
| `load` | the 1-minute load average is not below `machine.load.max`: `SQUAD_LOAD_MAX`, else machine.yaml, default 2 x the CPU count | new |
| `login` | the project's worker is `squad work` and `claude auth status --json` (`SQUAD_CLAUDE`, else `claude`) says `loggedIn: false`; asked once per pass and only for a card that would start; the pass writes one owner ask of kind `login`, none while one is open: `claude is not logged in on this machine` | new |
| `start` | the worker did not start; the record goes back to queued | Python failed the record |

Python's `main` (main is red) and `drift` (base: moved) holds need adapters this repo does not have yet; they come with
those adapters. The fence has no `queued -> waits_owner` move, so a dead end is the entry's kind and the worker record
stays `queued` with `hold: waits_owner`.

### Which main-health row judges main

`squad run` and the watch hold a card of a repo (not a `kind: fix-main` card) on that repo's main-health rows
(`runs/.main-health/<repo>.jsonl`, newest last) against the fetched `origin/main` commit B. A row for B judges it.
With no row for B, the newest row's commit A judges B when A is an ancestor of B and every path changed from A to B
matches one of the project's record globs (`spec.records`, [config.md](config.md)): a green A starts the card, a
red A holds it with `main red at A`. Any other case keeps the plain hold: a code path changed, A is not an ancestor,
or git cannot answer, and the card waits with `main B not judged yet; it starts after a green row for it`. So a
repo that commits records every few minutes is judged by its last real run, and a code change still waits for its
own row. A held finished run (`waits_main`) still ships only on a green row for B itself.

A card counts as merged when its record is `done`, or its merge request merged: the record's `mr_url`, else the one in
its run's shipped record (`Forge::shipped_mr`). A forge read that fails is asked up to 3 times (30 s each at most) before the card counts
as unmerged. Run and tick ask the forge before they take the locks, so a slow forge never holds another project's start.

### Gap pass

Each watch pass runs `spec.watch.passCommand` when set, then the watch, then the gap pass (`squad_adapters::gaps::pass`),
as `bin/squad gaps` did:

- The owner's words in `news/<key>.rework.md` start one rework round (`Engine::card_reworks`) once the card's worker
  left running and holds no lock: the run's `card.md` becomes the card as it is now, the session resumes, and a
  `decisions.jsonl` row and a `rework` event record it. A worker with no session or in another status gets a
  `rework` event, and its words wait in the card.
- A due schedule is posted (by the watch, else by the gap pass). Its message goes to the inbox of each lead or
  coordinator it mentions (a reminder also mentions its author); an owner's message with no mention goes to the
  project's partner (its lead, else its coordinator). A worker, a free channel and the one-off coordinator are not
  woken here.
- A sleeping lead (`lead.asleep`) is woken (`Lead::rouse`) once a worker record left running or queued, or a task reached
  its `inbox/`, after the lead fell asleep.

The lead's "now" line: `squad now <p> [<text> | --clear]` stores one line in `<p>/now.json` (`{"text","at"}`, whitespace
collapsed, cut at 200 characters, written under the file's lock). `squad now <p>` with no text only prints the line
(`{"text","at"}` or null) and changes nothing; `squad now <p> --clear` deletes it. The lead prompts and the
SQUAD.md that `start` writes tell the lead to call it after each step. `status --json` returns it as `lead.now`
(`status <p>`) and `leads[].now` (`status`) only while a line exists; `stop` and a lead falling asleep delete the file,
and `status <p>` shows it only while the project has a lead. The engine sets no line itself: a worker's or a card's
event is not the lead's step, and would overwrite the lead's own line.

`revive`, `schedule <p> add|list|rm` and `snooze <p> <thread> [until]` run in the binary; their recorded Python output
is in `tests/contract/gaps-*.json`.

### Forge budget

A watch pass reads the forge once, before its tick: one `mr-states` request with the url of every `waits_owner`
record and of every `after:` card that a queued card names. The tick and the watch then read those answers and send
no request of their own, and a failed read is not retried in that pass. The pass logs
`forge: requests this pass: <n>; this hour: <total> of <budget>`. `SQUAD_FORGE_BUDGET` (default 60) caps the requests
per project per hour; `<project>/forge.json` keeps the hour's start (`window`), its count (`sent`) and a rate-limit end
(`until`). Past the budget, a pass skips the forge read and logs `forge: budget spent until <time>` once. A
`rate-limit` answer (adapter schema) stops forge requests until its `reset` and is logged once. The owner's `run` and
`squad tick` still ask the forge themselves.
A workers dir that cannot be read fails the tick: no card starts on a count that may be short. A tick drops an entry whose record left the queue (running, stopping, done, cancelled, waits_owner,
needs_owner) or whose card's latest `outcome` event is the owner's `block`, given after it was queued. The owner's
`run` of such a card queues it again.

A card merged outside squad is closed by the owner or the lead: `end <p> <key> complete` on a `failed`, `stalled`,
`interrupted`, `stopped`, `waits_owner` or `running` record sets it `done` (a running attempt is stopped first), clears
`hold`, keeps the old `reason` as `prior_reason` and sets `finished`; the cards after it start on the next tick. It
refuses a `done` or `cancelled` record, and one whose merge request waits on the owner (merge or reject it instead), as
`cancel` does. The same close works on a `queued` record, which also leaves `queue.json` at once. `block` on a `queued`
record makes it `needs_owner` (reason kept) and takes it out of the queue; `release` leaves it queued. A card with a card file
but no worker record (it never ran) can be cancelled or completed by the lead or the owner; the record is then created
with its `key` and `repo`. A worker's own `complete` writes only the event. Python wrote only the event for every actor.

Each blocker is also written to the worker record (`status: queued`, `hold`, `reason`, `queued_at`) as Python's hold
does, so `bin/squad status` shows it. A start reserves the record (`running`, `reserved`, `dispatch`, `attempt`,
`retry_of`, `prior_status`) by compare-and-set on its status, then calls `Launch::start`.

### Review loop

With `spec.review.loop: true` in the applied squad.yaml ([config](config.md#specreview-the-review-loop); off by default: a
pass otherwise sends the forge only `mr-states`), each watch pass reads the merge request of a `waits_owner` worker (`Forge::mr_review`: an adapter
`mr-review` op, and `gh` or `glab` from the repo folder when there is no adapter command or it answers exit 2), at most
once per 300 s per card, and at most 5 reads in one pass (the card read longest ago first; the rest wait for the next pass); the poll time is written before the read, so a failed read waits as long. Only collaborators'
comments count (not bots, not the signed-in forge user, not thread replies; the app contract has the exact rules).
The last read is kept in `<project>/reviews/<key>.json`. An open comment not yet handed over starts a round: the
worker's `review_rounds` is raised under its lock, then the comments go to `inbox/` as an untrusted, fenced,
one-line-per-comment block, and a `review_round` event is logged. With `review_rounds` at `spec.review.maxRounds` (default 2) a new open comment raises
one ask instead (`needs-you.jsonl`). A new merge request on the card resets the counter and the cache; a lost cache
with rounds spent hands nothing again. The read is not counted in the forge budget.
`squad show <p> <key> --json` prints the file ([app contract](integrations/app-contract.md)).

### Board hygiene

- **A merged replacement closes the cards it replaced.** When the watch sees card `<k>-N` merged in the forge, it
  cancels `<k>` and every `<k>-M` (M < N) of the same project whose record is `failed`, `unmet` or `stopped`, or that
  has a card file and no record (`waiting`). The record gets `status: cancelled`, `reason: superseded: <k>-N, <merge
  request url>` and `finished`; the card's thread gets an `outcome` event `cancel` by actor `squad`. A running card, a
  card in another status, and a card whose merge request is open or that this pass did not read stay as they are.
  `forge_end`'s `done` record for `<k>-N` does not change.
- **The watch asks the owner about an orphan and a dead wait, once a day.** An orphan is a card file with no worker
  record and nothing to wait for (`squad status` shows `orphaned`). A dead wait is a card with no record, or a
  `queued` one, whose `after:` names an orphaned, `failed` or `cancelled` card. The first watch pass of each 24 hours
  (`_asked` in `watch.json`) posts one `decision@1` message to the owner in the card's thread: id
  `<p>:orphan-<key>` or `<p>:after-<key>`, actions `[restart, cancel]`, actor `squad`, text ending `Restart <key> or
  cancel <key>?`. A dead wait gets that question only, not the orphan one. A card whose dead wait is an orphan in the
  same project gets no question of its own: the orphan's question names it (`<key> is orphaned: ...; <n> cards wait on
  it: <a>, <b>`). The watch asks again only after the owner answered the last question (a `decisions.jsonl`
  row or a `decision` event with that id) and the state is still there. Every watch pass withdraws an open question
  whose state is gone (the card got a record, or its wait is now named by its orphan's question): a `decision` event
  with that id, verb `withdrawn`, actor `squad`. The watch never restarts or cancels such a
  card: the owner's answer does. `squad decide <p>:orphan-<key>|<p>:after-<key> restart|cancel` takes only an open
  question on a card with no record or a `queued` one. `restart` queues the card (hold `owner`, reason `restarted by
  <actor>`), and its `after:` still holds it. `cancel` makes the record `cancelled` with an `outcome` event by the
  actor. Either answer adds a `decisions.jsonl` row and a `decision` event in the card's thread. An agent session
  gets the same refusal as for any owner item.
- **A stopped card is one `stopped` item in the owner queue.** `squad queue` lists, per worker record, one item id
  `<p>:stopped-<key>` when the record is not `running`, `queued`, `done`, `cancelled` or `needs_owner`, has a
  `task_id`, and its attempt's outcome label is `progressed_failed`, `format_refused`, `blocked` or `interrupted`, or
  its verdict passed and no `SHIPPED.json` names a merge request (label `verified`). The item carries `key`, `label`,
  `reason` (the reason's first line), `run` (the task id), `hours` since `finished` and actions `[restart, cancel]`.
  It is not listed when a `stuck` item holds the card (`queue_id`), when the record or `SHIPPED.json` names a merge
  request, or when an `orphan-` or `after-` question on it is open. A queued card, including one held by `after:` or
  main health, is the watch's to start and is not listed. The items sort last (`priority` 4), oldest first.
  `squad decide <p>:stopped-<key> restart` queues the record (hold `owner`, reason `restarted by <actor>`,
  `prior_status: interrupted`, so the start resumes the run's session) and joins the open batch, or opens one, so the
  watch starts it; `cancel` makes it `cancelled` (reason
  `cancelled by <actor>`) with an `outcome` event `cancel` by the actor, as `squad end <p> <key> cancel` does. Either
  answer adds a `decisions.jsonl` row and a `decision` event, and any other verb is refused.

- **Task sources and tracker drafts.** Intake (the job that reads a project's `spec.sources`) writes two things in
  the project's state dir, and squad only reads them, except a draft's `status`:
  - `<p>/sources.json` after each pass: `{"version": 1, "sources": [{"name", "ok", "last_pass", "next_pass",
    "new_drafts", "error", "failed_passes"}]}`, one row per source. `failed_passes` counts failed passes in a row and
    goes back to 0 after a good one; `new_drafts` is what the last pass made.
  - `<p>/drafts/<source>-<source_id>.json`, one per tracker ticket: `source`, `source_id`, `kind`, `title`, `url`,
    `repo` (or `null`), `question` (when no repo fits), `status` (`open`, `approved` or `rejected`) and, optionally,
    `created_at`.

  `squad sources <p> --json` prints one line, `{"version": 1, "project", "sources": [{"name", "kind", "ok",
  "last_pass", "next_pass", "new_drafts", "open_drafts", "secrets": [{"name", "resolved", "via"}], "error"}]}`, one row
  per applied source (the `cards` source always), in `squad show`'s order. `ok`, `last_pass`, `next_pass` and `error`
  come from the source's `sources.json` row (`null` before its first pass), `open_drafts` counts its open draft files.
  `secrets` are the names in the source's `auth:`, each once; squad checks the references of each in order and the first
  that resolves wins, `via` being its scheme (`env` or `keychain`, `null` when none resolves). It checks only that a
  reference exists: an `env:` variable that is set and not empty, a `keychain:` item that macOS `security
  find-generic-password -s <name>` finds (its attributes only; no keychain elsewhere). `secrets` never carries a
  value or a reference; `error` is intake's own text, so intake keeps secrets out of it.

  `squad intake <p> [--json] [--dry-run]` is that intake, inside squad. It reads the applied `spec.sources` and, behind
  one match on the kind, reads each `github-issues` and `jira` source (other kinds are skipped with a line). A
  `github-issues` source: per repo in `repos`, the GitHub owner and name from the `origin` remote of the repo's checkout (`<root>/repos/<repo>/PATH`
  when set, else `<root>/../<repo>`; only a `github.com` origin), then `curl` GETs `https://api.github.com/repos/<owner>/<name>/issues`
  with `state=open`, `labels` and one query per `assignee:` handle, 100 a page up to 20 pages. The token comes from the
  source's `auth.token` secret (the first of its references that resolves: `env:NAME`, or `keychain:NAME` through macOS
  `security find-generic-password -s NAME -w`) and reaches curl only in a config on its stdin (`-K -`), never on argv. A
  pull request, or an issue on no listed assignee, is dropped. Each new issue writes `drafts/<source>-<repo>-<number>.json`
  (the fields above plus `text`, up to 2 KB with secrets removed); a ticket whose draft file exists in any status is not
  written again. `into: lead` writes the draft `approved` and the ticket as `<p>/inbox/<stamp>-intake-<source>-<id>.md`,
  its text quoted as untrusted data. A source runs again only after its `every`; a failed one (a refused secret, a repo
  with no GitHub origin, a curl or HTTP error such as `HTTP 401: Bad credentials`) gets `ok: false`, an `error` with no
  secret value in it and `failed_passes` plus one, and the other sources' passes stand. `sources.json` rows also carry
  `kind`, `open_drafts` and `secrets` (name, resolved, via). Text output is one line per file (`wrote ...`, or
  `would write ...` under `--dry-run`, which writes nothing), `skipped ...` and `error <p> <source>: ...` lines, then
  `intake <p>: <n> draft(s) written, <m> source error(s)`; `--json` prints `{"version": 1, "project", "dry_run",
  "sources": [<rows>], "files": [<paths>]}` instead. Exit 1 when a source failed, else 0.

  A `jira` source (Jira Cloud): `curl` GETs `<site>/rest/api/3/search/jql` (an `https://` site only, else no
  credentials are sent) with `jql`, `fields=summary,description,components,labels,assignee` and `maxResults=100`,
  following `nextPageToken` up to 20 pages. `assignee:` (an email or accountId each) turns the query into
  `(<query>) AND assignee in ("<handle>", ...)`, an `ORDER BY` kept at the end. Basic auth is `auth.user` and
  `auth.token`, each the first of its references that resolves, in a config on curl's stdin, never on argv. A returned
  ticket whose assignee (accountId or email) is on no listed handle is dropped; when Jira hid such an assignee's email
  and a handle is an email, the source fails with `Jira hid the assignee's email on <n> ticket(s) (<key>); list that
  person's accountId in assignee:`, and the tickets that matched still make drafts. The description, in Atlassian
  document format, becomes plain text, a paragraph, heading or list item a line. The repo is the first of: a component
  in `repo.byComponent`, a label in `repo.byLabel` or a `repo:<name>` label, then `repo.default`, each only when it is
  in `spec.repos` (or the source's own rules); none fits: `repo` is `null` and `question` asks the owner to pick from
  those repos, and under `into: lead` too the draft stays `open` for the owner, never the lead's inbox. Each ticket
  writes `drafts/<source>-<key>.json`, its url `<site>/browse/<key>`, under the same dedup, `every` and failure rules
  as above; a 401 is `HTTP 401` and a bad query `HTTP 400: <Jira's errorMessages>`.

  `squad tracker comment <p> <draft-id> [--text-file <f>] [--status in-progress]` is the lead's only write into a
  ticket intake read, served by the Intake adapter. `<draft-id>` is a draft file's
  name, `<source>-<source_id>`; the draft's `source` picks the applied jira or github-issues source and its
  `source_id` the ticket. `--text-file` posts the file's text, trimmed and with secrets removed: on Jira
  `POST <site>/rest/api/3/issue/<key>/comment`, a paragraph a non-empty line; on GitHub `POST
  /repos/<owner>/<repo>/issues/<n>/comments`, the owner and repo from the git origin of the `spec.repos` entry that
  `source_id` starts with, as intake finds them. `--status in-progress` (Jira only; on a github-issues draft it is
  refused, exit 1, and nothing is sent) GETs `.../transitions`, POSTs the one whose target status name is the source's
  `statuses.inProgress` (case ignored), and prints `moved <key> to <status>`; no such transition fails with `no
  transition of <key> leads to status "<status>" (it offers: <names>)`, unless the ticket is already in it (exit 0).
  A source with no `statuses.inProgress` prints `<source>: no statuses.inProgress set; nothing to move`. With both
  flags the transition is looked up first, so a ticket that cannot move gets no comment; then it comments and moves. Credentials resolve from the source's `auth` through `spec.secrets` as intake's do and go to
  curl on stdin (`-K -`), never argv; an error has them replaced by `[secret removed]`. One call per write, no retry.
  Exit 0 written or nothing to do, 1 refused (by squad or the tracker: `error <p> <source> <id>: <why>` on stderr), 2
  bad arguments or a draft id with no file, with the usage.

  `squad queue` adds two items, both in version 1 of the queue contract (no new kind, only new optional fields):
  - an open draft is one item id `<p>:draft-<source>-<source_id>` (the file's name), kind `question`, `project` the
    squad project, title `<source_id>: <title>`, detail its question, `source` `{"type": "intake", "url": <the ticket>,
    "session_id": null, "task_id": null}`, the extra fields `source_url` (the ticket) and `repo`, actions `[approve,
    reject, defer]`, `created_at` the draft's `created_at` or else the file's time. `squad decide` `approve` writes the
    draft, with `status: approved`, into the lead's `<p>/inbox/<stamp>-draft-<source>-<source_id>.md` and sets the
    file's status `approved`; `reject` sets it `rejected` and keeps the file, so intake never makes the ticket again;
    `defer` changes no file and hides the item for a day. A draft that is not `open` is not listed, so a second answer
    is refused as `no queue item`. An agent session gets the owner-item refusal for approve and reject.
  - a source of the applied config whose `failed_passes` is 2 or more is one item id `<p>:source-<name>`, kind `stuck`, risk `high`
    (`priority` 0), detail its `error`, `created_at` its `last_pass`, `source.type` `intake` with no url, actions
    `[defer]` (the owner's only). It leaves the queue by itself after the next good pass.

## squad.yaml

A project's `<p>/squad.yaml` and the machine's `machine.yaml`, their keys, defaults, errors and sources:
[config.md](config.md). `squad validate <p>`, `squad plan <p>` (or `diff`) and `squad apply <p>` check, show and
apply the committed file; the engine reads only the applied snapshot. `squad config <p> [--json]` prints each
effective value with its source. The watcher and the tick read `watch`, `lease` and `retries` from the snapshot on
each pass; the quiet ask comes at `quietAskSeconds` of no progress and the stop at `quietStopSeconds`.

## Worker launch

The engine reuses the worker side as it is: for the default pipeline, `bin/drain --card` builds the worktree, the jail and the
brief, writes `started` and `session` on the running record, and writes the end (`waits_owner` with `mr_url`, `done`
once merged, or `failed` with the reason) from the run's `verdict.json` and `SHIPPED.json`, all through the fence on
its `SQUAD_DISPATCH` and `SQUAD_ATTEMPT`. The binary names no pipeline path: the project's
`.claude/squad/<p>/squad.yaml`, once applied, sets the command shown under squad.yaml. What any worker (a harness)
gets and must give back is written down once as `squad.harness/v1-draft` in [harness.md](harness.md);
`squad harness check <p>` runs the project's worker against a throwaway card and names each point it keeps or breaks.

`squad ship <p> <run>` opens or updates the merge request for a passed run, waits for its CI and merges it when the
repo's `merge:` rules allow it, inside squad (a port of the Python ship script and its merge policy). The run is
`<pipeline.runs>/<run>/` with its `verdict.json` (overall must let it ship), `STATE.md` and the change uncommitted in
`worktree/`; the card is the one whose `<p>/workers/<key>.json` has `task_id` `<run>`. It stages the worktree in a
throwaway index and refuses, before anything moves, a tree with no change, a secret file name (`.env`, keys,
credentials), a token in an added line (the secret scan's patterns), a nested repository, a file over 5 MB, over 300
files or over 20 MB in all; the refusal names the file and the kind, never the value. The commit (title from
`STATE.md` `## title`, else the card title; trailers `Run:` and `Squad-Card: <p>/<key>`) has the worktree's `HEAD`
as its parent and moves no local ref; it is pushed to `<type>/<slug>` from the card title (a ticket key first; the card key when no word is left;
`-2`, `-3` when origin holds the name). The forge is `git config squad.forge` (`gitlab` or `github`), else the origin
host naming one: `glab mr create` or `gh pr create`, the body `## What and why`, `## How to check`, `## Risks / what to
watch` (a medium or high `## risk`, and the verdict's `not_verified`) and `## Details` from `STATE.md`, with every line that
starts like a GitLab quick action (`/` and a word not followed by another `/`, such as `/merge`) escaped, code blocks
included, and an `@name` outside a code block in backticks. An open request on the
branch (`glab api` or `gh api`) is reused instead of opening another. `SHIPPED.json` (`squad.shipped/v1`: `branch`,
`commit`, `target`, `mr_url`) is written before the push and again with the URL. A second call with its `mr_url` and an
unchanged worktree pushes nothing; one whose worktree changed since (a fix round) commits the new tree on top of the
recorded commit, pushes it to the same branch and records the new `commit`, so the same request shows the change. A
call whose commit is recorded with no request yet and whose worktree changed since is refused. A run whose verdict no
longer passes but whose request is open skips the open step and goes straight to the decision below. One call at a
time per run (a lock on the run directory). Error text carries no `user:password@` of a URL. The URL goes on the
worker record as `mr_url` (the status stays, through the fence on `task_id`).

Then the merge decision, in this order; the first rule that fails holds the merge and the request stays open:

0. A run whose `SHIPPED.json` already says `merge_state: merged` stays merged; squad asks the forge nothing more.
1. `<state>/<p>/repos/<repo>.yaml` has a `merge:` block ([config](config.md#merge-rules-when-squad-ship-merges-by-itself));
   with none, squad merges nothing. The repo is the worker record's `repo`, else the card's.
2. The verdict is `met` (or `all-met`); `met-with-unverified` and `unmet` wait for a person.
3. The origin's namespace (the first part of its path, `team` in `https://forge.example/team/app.git`) is in
   `merge.owners`. A company namespace is never listed, so its runs never merge by themselves.
4. No changed file matches `merge.hold`: the files `git diff --name-only --no-renames` lists from the worktree's `HEAD`
   to the shipped commit, and from the commit's merge base with `origin/<target>` when `SHIPPED.json` names a target,
   so a file committed inside the worktree still counts.
5. The run's `STATE.md` `## risk` level (`low`, `medium`, `high`; missing or unknown counts as `high`) is at most
   `merge.max_risk`. The built-in pipeline with `spec.ship.merge: rules` passes a risk worked out by code in its place ([config](config.md#pipeline-builtin-a-repo-with-no-other-tooling)).
6. CI on the shipped commit: squad reads the checks every 10 s for up to `merge.ci_timeout_s`. A red check holds at
   once, whatever `ci_required` says (`CI red: <names>`). CI counts as passed when two reads in a row show the same
   green checks (so a check that registers after the first read is still waited for), or a green read at the time
   limit; with `ci_required: false`, no check at all counts as passed the same way. At the time limit a check still
   running holds (`CI not finished in <n> s: <names>`), no check holds when `ci_required` is true
   (`CI required, none reported in <n> s`), and a forge that cannot be read holds whatever `ci_required` says
   (`CI could not be read in <n> s`).
7. The merge itself, pinned to the shipped commit; a refusal holds with `the merge failed: <forge error>`.

The CI read and the merge go through the forge adapter (`SQUAD_FORGE_COMMAND`, else `spec.pipeline.forge`) with two
`squad.adapter/v1` ops: `ci-checks` (`cwd`: the worktree, `url`, `sha`) answers
`{"checks": [{"name": "build", "state": "green"|"pending"|"red"}]}`, any other state counting as red; `merge` (`cwd`,
`url`, `sha`) answers exit 0 when merged, else `{"error": "<text>"}`. With no adapter (the built-in pipeline) squad asks
the forge itself: GitLab commit statuses through `glab api` (`success`, `skipped`, `manual` green; `failed`, `canceled`
red unless the job has `allow_failure`; the rest running) and `glab mr merge <url> --squash --yes --sha <commit>`;
GitHub check runs and commit statuses through `gh api` and `gh pr merge <url> --rebase --delete-branch
--match-head-commit <commit>`. A read that returns a full page of 100 checks (or a `total_count` above the rows it holds) counts as a forge that
cannot be read, so a check past the first page can never let a merge through. The forge token is the
one gh or glab already holds; squad stores none.

The result goes into `SHIPPED.json` as `merge_state` (`merged` or `held`) and `merge_why` (harness.md), written to a
side file and renamed over it. It prints the
URL, then `merged` or `not merged: <why>`, and exits 0; 1 with the reason when the request could not be opened or
updated; 2 for usage.

A start (Python's `_start_cards`):

- reserves `workers/<key>.json` by compare-and-set on its `status`, `dispatch` and `attempt`: `key`, `repo`, `card`
  (the card's absolute path), `status: running`, `pid: null`, `reserved`, `dispatch` (12 hex digits), `attempt`,
  `retry_of`, `prior_status`, `prior_reason`; a start that loses the compare-and-set starts nothing (blocker `start`);
- deletes `leases/<key>.json`, then runs the command from the root (the dir that holds `.claude/squad`) in its own
  process group, stdin closed, stdout and stderr appended to `logs/<key>.worker.log`. `{root}`, `{card}`, `{project}`,
  `{key}` and `{squad}` (the running binary) in an argument are filled in (`squad_adapters::worker_command`, which
  `squad harness check` shares); a relative program with a `/` is the root's;
- sets `SQUAD_PROJECT`, `SQUAD_DISPATCH`, `SQUAD_ATTEMPT`, and `SQUAD_MODEL`, `SQUAD_EFFORT`, `SQUAD_RUNNER` from
  `model.json` when set; `SQUAD_KEY` only from the queue's start (`squad tick`) and the owner's rework round, not from
  `squad run`'s, so a worker takes the key from `{key}` (harness.md);
- writes the child's `pid` unless the worker wrote its own first.
- when the command does not start, the record goes back to `queued` with this start's `prior_status` and
  `prior_reason` (Python fails it with `bin/drain did not start`).

A worker whose prior status is `interrupted`, or `failed` before its result (a session, and no verdict or a passing one
with no merge request), continues: `spec.worker.resume` with `{session}` filled in is added to the command, up to 3
times per fresh start, counted in `restarts.json` (`<key>: n`, `_why: {<key>: [reasons]}`); a fresh start clears its
count. Python's check that the session's transcript exists is not made.

`reap` runs first in every tick, under `<p>/run.lock`, so a reserved record without its pid yet is never taken for dead:

- the host slept when the wall clock moved more than the monotonic clock (`CLOCK_UPTIME_RAW` on macOS,
  `CLOCK_MONOTONIC` on Linux, as Python's `time.monotonic`) since `watch.json` `_pass`: each running lease's `until`
  and each `at` in `watch.json` move by the gap when it is `spec.watch.sleepMinSeconds` (60 s) or more (Python's `slept_by`). `_pass` is written only
  by a tick that has a running worker;

- a lease (`leases/<key>.json`, written by `squad lease` since the record's `started` or `reserved`) whose `until` has
  passed: the record goes `stopping`, the process group gets SIGTERM, `locks/<key>` goes unless a newer attempt holds
  it, the record ends `interrupted` and goes back to `queued` (hold `lease`, `prior_status: interrupted`) with a queue
  entry, the lease is deleted, and the card's thread gets a `lease_lost` and an `outcome: release` event. Prints
  `<key>: lease lost, back in the queue`. A lease is renewed instead (`by: heartbeat`, `step` kept) while the worker still
  works with no tool call, up to `spec.lease.heartbeatMaxSeconds` (3600 s) after its last step: a process below the worker's child that leads its own
  process group (`ps`), or its `log`, session transcript or subagent transcript changed since the lease's `at`.
  `SQUAD_HEARTBEAT_MAX_SEC` overrides that cap;
- a process that is gone (`kill(pid, 0)` fails, or no pid), with a session and a run (`task_id`), no `verdict.json` in that run, fewer than
  `restart_max` restarts in `restarts.json`, and no earlier loss in that restart chain (its reason not yet in `_why`): the same
  stop, ending `interrupted`, then back to `queued` (hold `lost`, reason `the worker process ended without writing its
  result; back in the queue`, `prior_status: interrupted`, `failures` unchanged). Its next start resumes the session,
  and `restarts.json` keeps the reason, so a second loss before a fresh start fails. Prints
  `<key>: died, back in the queue`. Python ends it `failed` at once. The watch's own dead-pid step (a one-shot
  `squad watch`, or a pass whose tick fails) applies the same rule;
- any other process that is gone: the same stop, ending `failed` with `the worker process ended without writing its
  result` (`failures` plus 1), or with the run's verdict when it has one. Prints `<key>: died`.

A record the worker ended itself is not running, so `reap` leaves it as it is.

### The pipeline the worker runs in

`Engine::pipeline(p)` reads the applied `spec.pipeline` (config.md). With no `pipeline` key every value is the default
pipeline's (the integration doc in `docs/integrations/` names its origin), so a project with no key changes nothing:

- **Run folder.** The tick, the queue's resume rule, the `after:` check and `squad status` read `verdict.json`,
  `SHIPPED.json` and `STATE.md` from `<pipeline.runs>/<task_id>/` under the root (default `runs`), through the Forge
  port's `run_file`, `run_has`, `run_text` and `shipped_mr_in`, each given the folder.
- **Worker.** The start runs `pipeline.worker` when squad.yaml names it, else `spec.worker.command`; with neither the
  card waits (`no worker command`). The default pipeline's worker is never started unasked.
- **Forge.** `squad tick`, `run` and `watch` ask the command `SQUAD_FORGE_COMMAND` names, else `pipeline.forge` when
  squad.yaml names it, else no forge.
- **Worker liveness.** The `WorkerLiveness` port (squad-core `ports`) holds the agent-specific signs of life: the note
  the lease hook (`pipeline.hooks.lease`, default `squad lease`) prints when a card got new words, whether the session
  or a subagent transcript changed since a time (the heartbeat), and the transcript size (the quiet watch).
  `ClaudeCode` in squad-adapters is the one adapter: the `hookSpecificOutput` JSON and `~/.claude/projects/*/<session>.jsonl`.
- **Lease hook.** When squad.yaml names `pipeline.hooks.lease`, a start passes it to the worker, `{project}` and `{key}`
  filled in, as `SQUAD_LEASE_HOOK`; the pipeline wires that command as its lease hook. With no such key nothing is added.
- **Worker log.** A start appends to `logs/<key>.worker.log` and links `logs/<key>.drain.log` to it, so a reader of the
  old name still reads the log. A regular drain log an older squad wrote moves into the worker log first.

Not yet through the pipeline: the owner's rework round, the board, the lead desk and the ship-held pass still read
`runs/`.

### The coding agent

`squad work` starts Claude Code through the `AgentRunner` port: `ClaudeCode` in `squad_adapters::agent` runs one
`claude -p` in the run's worktree with the settings in `spec.agent` (config.md), emits `Started` with the session id,
`Cost` with the JSON result's token counts and `Text` with the whole log, and returns the exit code; past the timeout
it kills the agent's process group and returns the error the card fails with. The worker reads a usage-limit stop from
the `Text` (`agent::limit_hit`, `agent::limit_until`), so the port carries no limit field. Ported from the default pipeline's
`bin/drain` (`launch`, `worker_env`, `LIMIT`, `limit_reset_until`, `cost`) without its plugin flags, token cap
or transcript-based "before any work" test: here no work means the worktree is as it was before claude started.

Two more things happen around the call. The secrets named in `spec.agent.env` are resolved at the start and set in
the agent's environment only; after the agent exits every occurrence of their values in `claude.log` becomes
`[secret removed]` (`ClaudeCode.env`, `ClaudeCode.notes`). And the worker reads `permission_denials` from the final
JSON in the log (`squad_adapters::denied`): a denial that is not yet allowed becomes one owner ask on the card
(`Engine::ask`, options `Allow once`, `Always for this project`, `No`), the record turns `queued` with `hold: ask` and
`ask: <id>`, `ask_rules` and `ask_lines` (session and worktree kept; the worker never reads a rule back from the run folder), and the tick holds it with the blocker `ask` while `Engine::ask_state(<id>)`
is `Open`. Once the ask is answered the tick starts the card as for any retry, and `squad work` reads the answer from
the feed before it resumes the session, or ends the card `failed` on `No`. config.md has the rules and files.

### The worker jail

On Linux `squad work` starts the agent under bubblewrap (`bwrap`), built by `squad_adapters::jail` (macOS: below). The whole
filesystem is mounted read-only; writable are the run folder (`runs/<task_id>/`, its `worktree/` included), the
agent's own state (`$CLAUDE_CONFIG_DIR`, else `~/.claude`, and `~/.claude.json`), `/dev` and the shared `/tmp`. The
home folder and the project checkout are bound read-only again after `/tmp`, so a checkout or home under `/tmp` stays
read-only too. Hidden (an empty read-only folder, or `/dev/null` for a file): every other entry in the runs folder,
`~/.ssh`, `~/.aws`, `~/.config/gh`, `~/.config/glab-cli`, `~/.kube`, `~/.gnupg`, `~/.config/gcloud`, `~/.azure`,
`~/.netrc`, `~/.git-credentials`, the ssh-agent sockets (`SSH_AUTH_SOCK`, `/tmp/ssh-*`, the agent sockets under
`$XDG_RUNTIME_DIR`) and the project checkout's files that `spec.worker.hide` names. `SSH_AUTH_SOCK` and
`SSH_AGENT_PID` are unset; `--die-with-parent` ends the jail with the worker.

- **No bwrap.** squad looks for `bwrap` on `PATH`, then in `/usr/local/bin`, `/usr/bin` and `/bin`. Not found, the
  card fails before its worktree is made with `the worker jail needs bwrap (bubblewrap) ...`; `spec.worker.jail: off`
  runs the agent unjailed (config.md). On a system that is neither Linux nor macOS the jail on fails the card the
  same way (`the worker jail runs on Linux and macOS only ...`): only `jail: off` runs an agent unjailed.
- **Worker log.** Before the agent starts, `squad work` writes `squad work: <key>: the agent runs jailed by bwrap`
  (or `sandbox-exec`) to its log, or `spec.worker.jail is off; the agent runs unjailed` when it is off.
- **Hidden paths.** A non-empty `spec.worker.hide` makes the run's worktree with `--no-checkout`, marks the matching
  tracked files skip-worktree and then checks out the rest: they are absent from the worktree and git counts no
  deletion, so the commit keeps them.
- **macOS.** The same `spec.worker.jail` and `spec.worker.hide` start the agent under `sandbox-exec -p <profile>
  /usr/bin/env -u SSH_AUTH_SOCK -u SSH_AGENT_PID claude ...`, the profile written by `squad_adapters::jail_mac` from the
  same paths, resolved (`/private/var`, never `/var`): writes are denied, then allowed in `/dev`, `/private/tmp` and
  the per-user temp folder (`$TMPDIR` when it is under `/private/var/folders`), denied again in home and the project
  checkout, allowed in the run folder and the agent's state. Reads, writes and unix-socket connects are denied under
  each hidden path above (credential paths even when absent, so a socket inside `/tmp/ssh-*` or `~/.gnupg` is closed
  too), and connects to every launchd agent socket. Rules are `subpath` only, no regex class over the runs folder.
  squad looks for `sandbox-exec` as for `bwrap` (`the worker jail needs sandbox-exec ...` when absent) and first starts
  an empty sandbox. When squad itself already runs inside one (`sandbox_apply: Operation not permitted`), the card
  fails, as with a missing `bwrap` on Linux; there is no fallback to the outer sandbox. The jail probes that need a
  live sandbox-exec (in `crates/squad-adapters/tests/jail.rs`) are `#[ignore]`d on macOS, since a jailed run cannot
  start them: run them on the host, outside any sandbox, with `cargo test -p squad-adapters --test jail --
  --ignored`. Inside a sandbox the generated profile is still compiled by sandbox-exec (exit 71 after the parse, 65 on
  a syntax error). Squad's other worker tests set `jail: off`, and the `squad harness check` tests, whose throwaway
  config has no worker section, put a pass-through `bwrap` and `sandbox-exec` on their `PATH`. The keychain is a
  service, not a file: the agent can still ask it for items, as Claude Code itself does.
- **Limits.** A run or a hidden file made after the agent starts stays readable; hidden files stay in git's objects
  (`git show HEAD:<path>`); the agent cannot update the project's git index, so it cannot stage, as its prompt asks;
  caches under home (`~/.cargo`, `~/.npm`) are read-only, so a build that must fetch fails inside the jail; the shared
  `/tmp` stays readable and writable, as in the Python worker's jail this one ports.

### The worker prompt

`squad work <project> <key> --print-prompt` reads `<project>/cards/<key>.md`, checks it with the default pipeline's
`bin/drain` field rules listed below (`squad_adapters::card_prompt::read`; the drain checks not ported yet close this
section), and prints the prompt a coding agent would get; it starts nothing and writes
nothing. A refused card prints `squad work: <project>/<key>: <why>` and exits 1. Plain `squad work` gives this prompt
to Claude Code when the card passes these checks, and the card's title and body when it does not.

- **Refused:** no card or no front matter; an empty body; an empty or absent `title`, `repo`, `tests`, `behaviour`,
  `untouched`, `touches`, `stop_if`, `wiki`, `evidence` or `not_verified` (all gaps named in one line:
  `<key>.md needs its definition of done first: <fields>`); a `category`, `effort`, `model` or `model_rule` outside
  the drain's values; a `repo` not in the applied `spec.repos` (`<repo> is not in the project's repos: (<list>)`).
- **Path lists:** `touches` and `untouched` split on commas, trimmed, empties dropped.
- **Templates:** `<project>/prompts/worker.md` is the prompt; `unattended.md`, `ship.md`, `quiet-builds.md` and
  `test-first.md` fill its `{unattended}`, `{ship}`, `{quiet_builds}` and `{test_first}` (the last only with
  `spec.agent.testFirst: true`, see config.md). A missing or empty file falls back to the short built-in text
  (`card_prompt::BUILTIN_TEMPLATES`). Each `{name}` (lowercase and `_`) is a card field, or `{project}`, `{key}`,
  `{body}` (the trimmed card body), `{author}` (default `squad`) and `{done_condition}` (default
  `<behaviour> These pass: <tests>. Evidence: <evidence>. Not verified: <not_verified>.`). A line naming an empty or
  absent known field is left out, so an optional field such as `{base}` or `{refs}` takes its line with it. A name that is
  neither a field the card holds nor a known one (`card_prompt::KNOWN`) stays as written, so a typo such as `{stopif}`
  shows in the prompt instead of losing its line. Other braces stay as written, and a filled-in value is never scanned
  again. A card with Windows line ends (CRLF) is read as if it had plain ones.

Not ported from the drain yet: its version-2 card form (`goal`, `done`, `forbidden`), the look check (a style word
needs `refs:`), and card_scope's comment-rewording, `writes:` and config-reader checks.

## Byte compatibility

- JSON is written as `json.dumps(data, ensure_ascii=False, indent=1)`: keys in their order, `": "` and `","`
  separators, no trailing newline. Numbers are kept as Python writes them (`1e+20`, `-0.0`). The hook output uses
  `indent=None` (`", "` separators).
- Timestamps are `%Y-%m-%dT%H:%M:%SZ` in UTC, seconds rounded down.
- A temp file `<name>.<pid>.tmp` in the same dir is fsynced, then renamed over the target. Python skips the fsync;
  the bytes are the same.
- The lock is a BSD `flock` on `<record>.lock`, the same lock Python's `fcntl.flock` takes, so Python and Rust
  writers exclude each other.
- `tests/py/` holds the fixtures, recorded once from the retired Python squad; they are the oracle and are never
  re-recorded or edited. Each test compares bytes: every `(from, to)` status pair, the `expect` cases, a record Python wrote and Rust moved, and the
  lease cases.
- `tests/py/owner.json` holds the owner queue cases, recorded once from the retired Python squad
  and kept as the oracle: one world (shipped merge requests, proposals, stub
  `glab`, `gh` and a stub Forge adapter), then `queue --json`, `queue` and each `decide` verb in order.
  `crates/squad-cli/tests/owner_queue.rs` replays them on the binary: same exit and stderr, same JSON keys and types,
  same stdout bytes.

## Plan: ports and adapters

The engine talks to the world only through ports. `squad_core::ports` holds the target traits; `squad-fakes` holds
an in-memory fake of each, and the contract tests run the core's types against them. The MVP code above still uses
its first, file-shaped ports (`Store`, `Load`, `Forge`, `Launch`, `Ops`); each moves onto its target port when its
subcommand moves behind the Engine API. `Clock` is already the target port (wall `now` and monotonic `mono`).

| port | trait (in `squad_core::ports`) | the default pipeline's first adapter | MVP port it replaces |
|---|---|---|---|
| Trigger | `name`, `poll` yields `WorkItem`s; one item per dedupe key | CLI, inbox, board, schedule | none: the CLI and `cmds` read their input directly |
| Executor | `capabilities` (network egress allowlist, declared secret references), `open` (secrets injected at run time, a forge credential refused), `close` | a git worktree plus bwrap on Linux or the macOS jail | `queue::Launch` (the worktree side) |
| AgentRunner | `run(spec, workspace env, resume session)` streams `AgentEvent`s (started with the session id, progress, cost, text) and returns the exit code | Claude Code; it reports transcript growth as its progress signal | `queue::Launch`, `cmds::Ops::transcript` |
| Verifier | `verify(task id, named commands, env)` gives a `squad.verdict/v1` JSON; the env is the whole env, nothing inherited | the default pipeline's `bin/evidence` and `bin/verdict-json`, in a clean env | `queue::Forge::run_file` (it reads the verdict file) |
| Forge | `open_merge_request`, `state`; there is no merge method on the port, by design: only `squad ship` merges, in the adapters, under the repo's `merge:` rules | GitHub and GitLab, as the default pipeline's `bin/ship-run` does today | `queue::Forge` |
| Notifier | `reply(source, text)`: the answer goes to the work item's own source | inbox and board | none: `cmds` writes the inbox and board directly |
| Store | `get`, `put_if` (compare-and-set on a version; a stale expect is refused and nothing is written; a put is whole or not at all), `append_event`, `list`, `lock` (one writer per project) | files under the state dir (`run.lock` per project) | `engine::Store` |
| Clock | `now`, `mono`, `sleep` | the system clock | the same trait |

## Model

`squad_core::model` holds the types the ports carry:

- `WorkItem`: a stable `id`, a `kind` (a card is one kind), a `Source` (the adapter's name, the item's external id,
  the thread or issue link), and a `dedupe_key` (today's `--request-id`).
- `Worker`: the status of one attempt (`workers/<key>.json`). `Lease`: a worker's claim until a time. `Event`: one
  line of the event log, the fields of [observability.md](observability.md) section 1.
- `Project`: a namespace with its own `Limits`, `Budget` (observability.md section 4), secret references
  (`env:NAME`, never a value), merge rules and state (active or archived).
- `Touch`: one row of the cross-project touches index (project, repo, card key, touches globs, status).

Two rules for unknown fields, side by side:

| record | unknown field | why |
|---|---|---|
| status records (`workers/<key>.json`, leases, queue entries, events) | kept in place: `Worker` holds the whole record in its order and reads the known fields through accessors, so a write after a read is byte-equal | byte compatibility with Python, which writes fields Rust does not know yet |
| committed spec resources (`squad.yaml`, `machine.yaml`) | refused with the file and line | a typo in a committed spec must fail, not be ignored |

## Resource kinds

`Squad` is the only kind today (`squad.yaml`). `Blueprint`, `Worker`, `Automation`, `Runner` and `Scorer` are
reserved names. They map onto the ports so: a `Runner` configures an AgentRunner plus an Executor; a `Worker` is the
status of one attempt, not a spec; an `Automation` configures a Trigger; a `Scorer` reads the event log; a
`Blueprint` is the run plan of [blueprint.md](blueprint.md).

## Engine API: one method per subcommand

`squad_core::api::Api` has one method per subcommand of the Python `bin/squad` `main()`, each with its own
request type (`QueueRequest`, `DecideRequest`, ...) and response type (`QueueResponse`, ... ; each is `Reply` for
now: text or JSON, and an exit code, the Python contract). `Engine` implements `Api`, and every method answers
`ApiError::Unimplemented(<name>)` today. A flag with no value fails before the call, as Python's `opt` does: `squad: <flag> needs a value`, exit 1. `tests/subcommands.txt` lists the subcommands; the `api!` list in
`api.rs` makes both the methods and `SUBCOMMANDS` from one table, and `crates/squad-fakes/tests/api.rs` checks the
two lists are equal and that each method answers with its own name. `squad config <project>`, `squad show <project>
--json`, `squad sources <project> --json`, `squad verdict <p> <task_id>`, `squad evidence <p> <task_id>`, `squad work <p> <key>`, `squad ship <p> <run>`, `squad run-info <p> <key> --json` and `squad harness check <p>` run in `main.rs` outside the list (`intake` and `tracker` are in the list, served by the Intake adapter); the Python forms `thread`, `config` with no project and `config --max-workers` are gone.

`queue` and `decide` are ported behind their `Api` methods: `owner::Front` holds the Engine, the `Desk` port (the
runs, the Forge adapter's `mr-info` and `mr-description`, the forge actions, queue cards, the runner's
`prepare-worker` for a rework round, a proposal's patch) and `Ops`. `queue` lists shipped merge requests that wait
for the owner (with rework rounds and stacked chains) and proposals with a filled diff; stuck drain cards, failed
cards, stalled workers and blocked runs stay in Python until a later card. A rework round's runner is the first word
of the project's `spec.worker.command`; with none, `decide` refuses and names where to set it.

The CLI sends every listed subcommand that Rust has not ported to its `Api` method; it prints
`squad: <name>: not supported by this binary` and exits 2. The ported ones (`lease`,
`run`, `end`, `tell`, `inbox`, `watch`, `status`, `config <project>`, and the board thread calls `post`, `read`,
`react`, `resolve`, `settle`, and the lead desk's `context`, `propose` and `commands` in `squad_adapters::lead`) and
the Rust-only ones (`tick`, `setup`,
`plan`, `apply`, `doctor`) still wire their adapters in `main.rs`; `crates/squad-cli/tests/thin.rs` lists those
functions and fails on any other that names a Store or an adapter. Each moves behind its `Api` method in its own
card; then `main.rs` builds the Engine once and does nothing else.

The lead's desk runs behind the Lead adapter's `Api` methods (`crates/squad-adapters/src/lead.rs`): `lead`,
`lead --stop`, `wait` (one line: `inbox:`, `worker <key>:`, `rearm:` after `SQUAD_REARM_SEC`, default 25 minutes,
`asleep:` when idle, or `replaced:` with exit 6 when a newer wait owns `listen.pid`), `report` (a topic file, or
`--batch <id>` with the Decided-for-you lines on stdin), `unread` and `unarchive`. A `tell` to a free channel opens
a thread and, from the owner, starts its answering session (`Lead::free_tell`); a `tell` to a sleeping lead resumes
it in the background (`Lead::rouse`). `wait` does not run the gap pass, and the free-channel `tell` does not parse
mentions or a leading slash command; `crates/squad-cli/tests/lead_desk_rest.rs` compares each with the Python output
in `tests/contract/lead-desk-*.json`.

`squad snapshot --json` puts what an app paints on start into one read: `squad status --json` (machine, leads with
their now line, model and effort, inbox), `asks` from `needs-you`, and per project its `status <p> --json`, its live
cards' front matter (a field longer than 300 characters is left out and named in the card's `long`), and its queue
in start order with a 1-based `position`. Thread heads are in each project's `status.threads` only. It lists the
launch agents once for all projects.

`squad history <p> <thread> [--since <n>] [--json]` prints one thread's events (a card key names the card's own thread),
read only, with the cursor `last`; with `squad chief history` and `squad inbox <p> --json` it gives an app on another
machine the texts it would otherwise read from files. They live in `crates/squad-adapters/src/history.rs`; the secret
scrub is `secrets::scrub`, shared with intake.

`squad lead-live <p> [--json]` prints the lead's current turn (tool steps and the reply so far) from the tail of its
Claude Code transcript, read only; it lives in `crates/squad-adapters/src/live.rs` and finds the file with
`lead::transcript_exact`.

`squad lead-chat <p> [--json]` (`journal.rs`: `lead_thread`, `lead_thread_peek`) names the project's lead chat in
`<p>/lead-thread`: the oldest unresolved non-card thread (by `created`, then id) or `lead`, written once under the file's
lock; it is the only writer. `squad tell` appends a `message` event with `tell: <inbox name>` to that thread only when the
file exists, a lead or coordinator cannot resolve it, and `squad snapshot --json` reports the id without writing.

A thread id is known when it is a lowercase slug with a journal or card, or when it is made of ASCII letters, digits
and `-` (an old tell-stamp name such as `20261210T110339-16776`) and `<p>/threads/<id>.events.jsonl` is exactly one of the
names the folder lists (`Engine::known_thread`). A lead or coordinator cannot open a thread with `squad post <p> -`: only
the owner or the chief opens a topic (`squad-lead-thread`).

Agent Cockpit reads squad state today through `status --json`, `status <p> --json`, `sources <p> --json`,
`queue --json`, `decide`,
`tell`, `propose`, `commands --json` and the board calls (the Cockpit compatibility notes, section 2). Those are
the first methods the daemon socket serves.

The lead desk's helpers answer as Python's do. `context <p> [--json]` gives squad-guard's lead context (the lead line,
SQUAD.md and LEAD.md at HEAD, the skill SQUAD.md names, memory.md without expired lines and secrets), cut to 24 KB.
`propose <p> <slug> <title>` writes `<p>/proposals/<date>-<slug>.md`; a `lead-md-` or `squad-md-` slug takes the
new file on stdin and puts a one-hunk diff in it. `commands --json` reads the project's and the user's skill and
command folders, without plugins, then squad's own commands an app may call (`source: "squad"`, listed in `crates/squad-cli/src/catalog.rs`; their arguments and output are in [app-contract.md](integrations/app-contract.md)). `crates/squad-cli/tests/lead_helpers.rs` replays the output in
`tests/py/`, recorded once from the retired Python squad and kept as the oracle. A fake token the redaction cases need sits in a fixture as a placeholder,
with its parts in the fixture's `fake` table; the test joins the parts at run time, so no file holds a token shape.

The board thread calls write the journals and files of the Cockpit compatibility notes, section 5. Each case in
`tests/board/` was recorded once from the retired Python squad (on a fixed clock), is the oracle, and is replayed byte for byte by `tests/contract/run.rs`. A new thread (`-`) and
an inbox file name end in random hex, so `crates/squad-cli/tests/board_threads.rs` covers them by shape. `post`
refuses, before it writes anything, what the binary does not run yet: a slash command, `--schema`, `--data`, `--as`,
the owner's reply that would rework a waiting decision, and the owner's message to a free channel's thread session.
`react` refuses the owner's reaction to a free channel's lead for the same reason.
A free channel (`squad channel <name> [--responder <project>] <instruction>`) may name a default responder: the
`responder: <project>` line under `channel: free` in its `SQUAD.md`. `squad channel <name> --responder <project|none>`
changes it, `squad channel <name>` prints its settings (`project`, `channel`, `name`, `responder`, `members`). In
`post` to a free channel, `@<project>` (outside code) is `@lead-<project>`, and each mentioned lead gets the message through `deliver`, as a `tell`
does. A message from the owner that mentions nobody goes to the lead that last asked the owner in that thread, else
to the responder, else (no responder) is refused as before; the same holds when it names only non-leads. A mention name ends at a word boundary, and a mention of another free channel is refused. The responder edit is an atomic write under the store lock. An unknown `@name` is refused before any write. In a free
channel the post result also has `leads`, the leads that got the message.
The owner's message to a project with no lead waits in the coordinator's `inbox/`; only a batch wake starts a coordinator (Event wake).

## Namespaces

- A project is a namespace. Core reads and writes only that project's dir under the state root.
- One exception: the cross-project touches index (`Touch` rows: repo, touches globs, status). Python's `start_cards`
  reads every project's running workers today to find a touches overlap; under namespaces core reads the index and
  nothing else of another project.
- A project's merge rules are its own. A corporate project sets every risk to `owner` (`Project::owner_merges_only`),
  and the Forge port has no merge method; `squad ship` merges only a repo whose `merge:` block names the namespace in
  `owners`, so a company repo never merges without the owner.
- Secrets are references per project; the Executor injects their values at run time and never a forge credential.

## Plan: the squad-d daemon

Plan only; nothing of it is built.

- `squad-d` is a long-running process per machine. It runs the reconcile pass (today's `watch`) on a timer and on
  events (a state file change, a socket call).
- It serves the same Engine API over a local Unix socket: HTTP/JSON, one route per `Api` method, request and
  response as the method's types. The socket file has mode 0600 in a dir only the owner reads; no TCP port.
- The CLI calls the Engine in-process, or forwards to the socket when `squad-d` runs. Either way one writer per
  project holds `run.lock`.
- No async runtime. `squad-d` serves the socket with `std::os::unix::net::UnixListener`, one thread per connection
  and a small HTTP/1.1 reader for one request per connection; the reconcile timer is a thread. If that is not enough,
  the one dependency to add is `tiny_http`, as its own decision.

## Dependencies

squad-core has no third-party dependency, on purpose. squad-adapters has one: serde-saphyr 2.2.0 reads squad.yaml
(serde_yaml is archived; on crates.io 2026-12-04 serde-saphyr had 20.6M recent downloads and a 2026-11-18 release,
yaml_serde 7.3M and a 2026-08-18 release). It hands squad-core a `Node` tree through the `Yaml` port. The lead notes
named the usual crates; each other one is left out:

| crate | why not now |
|---|---|
| `clap` | the CLI parses Python's exact argv shapes and usage text byte for byte; a hand parser is shorter than teaching clap Python's errors |
| `serde`, `serde_json` (`preserve_order`) | `squad_core::json` already keeps key order and Python's number and separator bytes, which `serde_json` does not write |
| `anyhow`, `thiserror` | errors are small enums (`ApiError`, `StoreError`, `ExecError`) and `io::Error` |
| an async runtime | see the daemon plan: threads and a Unix socket |
