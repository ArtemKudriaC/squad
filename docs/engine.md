# Engine (MVP core)

The MVP core that the queue and the worker launch build on. It runs on ai-core's state dir (`.claude/squad/`)
beside the Python `bin/squad`, so every file it writes is byte-equal to what Python writes.

## Crates

| crate | holds |
|---|---|
| `squad-core` | the model: card parsing (`card`), the worker-record fence (`fence`), `squad.yaml` and `machine.yaml` and the machine.yaml writer (`config`), Python-style JSON (`json`), the queue and its tick (`queue`), the `Store`, `Clock`, `Load`, `Forge` and `Launch` ports and `Engine` |
| `squad-adapters` | `FileStore` (atomic write, flock), `SystemClock`, `SystemLoad`, `CommandLaunch`, `AdapterForge`, the Claude Code hook output of a lease; `services` (launchd and systemd unit files, the install record, plan and apply, and the `ServiceManager` port with its `Ctl` adapter for launchctl or systemctl) and `setup` (setup's questions; each project lists its jobs in `.claude/squad/jobs.yaml`, else the built-in `default-jobs.yaml`), see config.md |
| `squad-cli` | the `squad` binary: parse args, call one `Engine` method, print |

`squad-core` names no agent runner, forge, sandbox or ai-core path: `crates/squad-core/tests/purity.rs` checks its
source. No crate has a third-party dependency.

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
| `Engine::reap(p, host)` | a running worker whose lease ran out is stopped (`interrupted`) and its card queued again; one whose process is gone is `failed` | `bin/squad` `leases_due`, `watch` |
| `Engine::tick_loop(p, host, every, rounds)` | `tick`, then `Clock::sleep(every)`, `rounds` times or forever | `bin/squad` `watch --loop` |
| `Engine::merged(p, key, host)` | done, or its merge request merged | `bin/squad` `merged` |
| `Engine::status(p, forge)` | the project's cards as rows, read only: running, the queue in start order, the owner's, the rest | `bin/squad` `status` |
| `Engine::digest(p)` | the dead ends and the cards queued over 2 hours, for the needs-you feed | new |
| `Card::parse(text)` | `---\n(.*?)\n---\n(.*)`: front matter `key: value` lines (unknown keys kept, a repeated key keeps its last value) and the body | `bin/drain` `parse_card` |

## CLI

`squad lease <project> <key>` reads the hook event on stdin. It prints the `hookSpecificOutput` JSON when the card
has news, else nothing. The state root is `$SQUAD_ROOT/.claude/squad`. Without `SQUAD_ROOT`, it is the first `.claude/squad` above the binary
(as Python finds its repo), then above the current directory; with none, the run exits 1 and names `SQUAD_ROOT`. The lease runs
for the applied `spec.lease.seconds` (default 300 s); `SQUAD_LEASE_SEC` overrides it.

`squad tick <project> [--loop]` runs one tick and prints one line per queued card (`started <key>`, `waiting <key>:
<kind>: <text>`, `dropped <key>: <why>`). `--loop` ticks every `SQUAD_TICK_SEC` seconds (60 to 120, default 60).
`SQUAD_LOAD_MAX` overrides the load limit.
The applied `spec.worker.command` of `<project>/squad.yaml` starts a worker (see Worker launch); without it no card starts
(blocker `start`). `SQUAD_FORGE_COMMAND` is a `squad.adapter/v1` command (as Python's
`bin/corrections adapter`) asked for `mr-state`; without it a merge request counts as unmerged.

`squad status <project> [--json]` reads only: it writes no `state.json` and emits no event, unlike Python's `status`,
so a Cockpit poll is not a write. Rows come in four groups:

- `running` (and `stopping`), by `started`: `<status>: <key>, step <name> <n>/<of>, started <ts>, last progress <ts>`
  (`none` when absent). The step is the last of Python's `STEPS` whose file `runs/<task_id>/` holds; a worker without
  `task_id` has no step (Python's find-run fallback is not ported). The last progress is `watch.json` `<key>.at`.
- `queued`, in the tick's start order (priority, then `queued_at`), skipping an entry the tick drops (its record left the queue, it has no card, or the owner blocked it):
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

## Queue

`<project>/queue.json` holds one entry per card that cannot start yet:

```json
[
 {
  "project": "ai-core",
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
| `limit` | the record's `hold` is `limit` and its `until` is still ahead | `limit` |
| `touches` | a running card of the same repo, in any project, shares a `touches:` path | `touches` |
| `slots` | the project runs its cap (`workers.max`: squad.yaml, else `<p>/model.json` `workers`, default 3; [config.md](config.md)) | `slots` |
| `machine` | the machine runs its cap over all projects (`machine.workers.max`: machine.yaml, else `config.json` `max_workers`, default 6) | `machine` |
| `load` | the 1-minute load average is not below `machine.load.max`: `SQUAD_LOAD_MAX`, else machine.yaml, default 2 x the CPU count | new |
| `start` | the worker did not start; the record goes back to queued | Python failed the record |

Python's `main` (main is red) and `drift` (base: moved) holds need adapters this repo does not have yet; they come with
those adapters. The fence has no `queued -> waits_owner` move, so a dead end is the entry's kind and the worker record
stays `queued` with `hold: waits_owner`.

A card counts as merged when its record is `done`, or its merge request merged: the record's `mr_url`, else the one in
its run's shipped record (`Forge::shipped_mr`). A forge read that fails is asked up to 3 times (30 s each at most) before the card counts
as unmerged. Run and tick ask the forge before they take the locks, so a slow forge never holds another project's start.
A workers dir that cannot be read fails the tick: no card starts on a count that may be short. A tick drops an entry whose record left the queue (running, stopping, done, cancelled, waits_owner,
needs_owner) or whose card's latest `outcome` event is the owner's `block`, given after it was queued. The owner's
`run` of such a card queues it again.

Each blocker is also written to the worker record (`status: queued`, `hold`, `reason`, `queued_at`) as Python's hold
does, so `bin/squad status` shows it. A start reserves the record (`running`, `reserved`, `dispatch`, `attempt`,
`retry_of`, `prior_status`) by compare-and-set on its status, then calls `Launch::start`.

## squad.yaml

A project's `<p>/squad.yaml` and the machine's `machine.yaml`, their keys, defaults, errors and sources:
[config.md](config.md). `squad validate <p>`, `squad plan <p>` (or `diff`) and `squad apply <p>` check, show and
apply the committed file; the engine reads only the applied snapshot. `squad config <p> [--json]` prints each
effective value with its source. The watcher and the tick read `watch`, `lease` and `retries` from the snapshot on
each pass; the quiet ask comes at `quietAskSeconds` of no progress and the stop at `quietStopSeconds`.

## Worker launch

The engine reuses the worker side as it is: for ai-core, `bin/drain --card` builds the worktree, the jail and the
brief, writes `started` and `session` on the running record, and writes the end (`waits_owner` with `mr_url`, `done`
once merged, or `failed` with the reason) from the run's `verdict.json` and `SHIPPED.json`, all through the fence on
its `SQUAD_DISPATCH` and `SQUAD_ATTEMPT`. The binary names no ai-core path: ai-core's
`.claude/squad/ai-core/squad.yaml`, once applied, sets the command shown under squad.yaml.

A start (Python's `_start_cards`):

- reserves `workers/<key>.json` by compare-and-set on its `status`, `dispatch` and `attempt`: `key`, `repo`, `card`
  (the card's absolute path), `status: running`, `pid: null`, `reserved`, `dispatch` (12 hex digits), `attempt`,
  `retry_of`, `prior_status`, `prior_reason`; a start that loses the compare-and-set starts nothing (blocker `start`);
- deletes `leases/<key>.json`, then runs the command from the root (the dir that holds `.claude/squad`) in its own
  process group, stdin closed, stdout and stderr appended to `logs/<key>.drain.log`. `{root}`, `{card}`, `{project}`
  and `{key}` in an argument are filled in; a relative program with a `/` is the root's;
- sets `SQUAD_PROJECT`, `SQUAD_KEY`, `SQUAD_DISPATCH`, `SQUAD_ATTEMPT`, and `SQUAD_MODEL`, `SQUAD_EFFORT`,
  `SQUAD_RUNNER` from `model.json` when set;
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
- a process that is gone (`kill(pid, 0)` fails, or no pid): the same stop, ending `failed` with `the worker process
  ended without writing its result`. Prints `<key>: died`.

A record the worker ended itself is not running, so `reap` leaves it as it is.

## Byte compatibility

- JSON is written as `json.dumps(data, ensure_ascii=False, indent=1)`: keys in their order, `": "` and `","`
  separators, no trailing newline. Numbers are kept as Python writes them (`1e+20`, `-0.0`). The hook output uses
  `indent=None` (`", "` separators).
- Timestamps are `%Y-%m-%dT%H:%M:%SZ` in UTC, seconds rounded down.
- A temp file `<name>.<pid>.tmp` in the same dir is fsynced, then renamed over the target. Python skips the fsync;
  the bytes are the same.
- The lock is a BSD `flock` on `<record>.lock`, the same lock Python's `fcntl.flock` takes, so Python and Rust
  writers exclude each other.
- `tests/py/` holds the fixtures, recorded from Python with `python3 -I tests/py/record.py ../ai-core tests/py` until
  squad-contract-recorder lands. Each test compares bytes: every `(from, to)` status pair, the `expect` cases, a record Python wrote and Rust moved, and the
  lease cases.
