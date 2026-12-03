# Engine (MVP core)

The MVP core that the queue and the worker launch build on. It runs on ai-core's state dir (`.claude/squad/`)
beside the Python `bin/squad`, so every file it writes is byte-equal to what Python writes.

## Crates

| crate | holds |
|---|---|
| `squad-core` | the model: card parsing (`card`), the worker-record fence (`fence`), `squad.yaml` (`config`), Python-style JSON (`json`), the queue and its tick (`queue`), the `Store`, `Clock`, `Load`, `Forge` and `Launch` ports and `Engine` |
| `squad-adapters` | `FileStore` (atomic write, flock), `SystemClock`, `SystemLoad`, `CommandLaunch`, `AdapterForge`, the Claude Code hook output of a lease |
| `squad-cli` | the `squad` binary: parse args, call one `Engine` method, print |

`squad-core` names no agent runner, forge, sandbox or ai-core path: `crates/squad-core/tests/purity.rs` checks its
source. No crate has a third-party dependency.

## Engine API

| call | does | Python source |
|---|---|---|
| `Engine::put_worker(p, key, data, expect)` | writes `workers/<key>.json` under `workers/<key>.json.lock` when every `expect` field still holds and the status move is in the graph; else `Refused` with Python's text and nothing written | `bin/squad_fence.py` `put` |
| `Engine::lease(p, key, payload, lease_sec)` | writes `leases/<key>.json` (`until` = now + lease, plus a `PreToolUse` Bash timeout up to 600 s); after a `PostToolUse` step it takes `news/<key>.md` and returns its words | `bin/squad` `lease` |
| `Engine::config(p)` | reads `<p>/squad.yaml`; a missing file gives the defaults | new |
| `Engine::run(p, key, host)` | starts the card now when it can start, else puts it in `<p>/queue.json` once with its blocker | `bin/squad` `start_cards` |
| `Engine::tick(p, host)` | one pass over the queue in start order: starts what may start, sets every other entry's blocker | `bin/squad` `advance` |
| `Engine::tick_loop(p, host, every, rounds)` | `tick`, then `Clock::sleep(every)`, `rounds` times or forever | `bin/squad` `watch --loop` |
| `Engine::merged(p, key, host)` | done, or its merge request merged | `bin/squad` `merged` |
| `Engine::digest(p)` | the dead ends and the cards queued over 2 hours, for the needs-you feed | new |
| `Card::parse(text)` | `---\n(.*?)\n---\n(.*)`: front matter `key: value` lines (unknown keys kept, a repeated key keeps its last value) and the body | `bin/drain` `parse_card` |

## CLI

`squad lease <project> <key>` reads the hook event on stdin. It prints the `hookSpecificOutput` JSON when the card
has news, else nothing. The state root is `$SQUAD_ROOT/.claude/squad`. Without `SQUAD_ROOT`, it is the first `.claude/squad` above the binary
(as Python finds its repo), then above the current directory; with none, the run exits 1 and names `SQUAD_ROOT`. `SQUAD_LEASE_SEC`
overrides the 300 s lease.

`squad tick <project> [--loop]` runs one tick and prints one line per queued card (`started <key>`, `waiting <key>:
<kind>: <text>`, `dropped <key>: <why>`). `--loop` ticks every `SQUAD_TICK_SEC` seconds (60 to 120, default 60).
`SQUAD_LOAD_MAX` overrides the load limit. `SQUAD_WORKER_COMMAND` starts a worker with the card path and the key as its
last two arguments and `SQUAD_PROJECT`, `SQUAD_KEY` set; without it no card starts (blocker `start`). squad-rs-run-launch
replaces it with `spec.worker.command`. `SQUAD_FORGE_COMMAND` is a `squad.adapter/v1` command (as Python's
`bin/corrections adapter`) asked for `mr-state`; without it a merge request counts as unmerged.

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
| `slots` | the project runs its cap (`<p>/model.json` `workers`, 1 to 10, default 3) | `slots` |
| `machine` | the machine runs its cap (`config.json` `max_workers`, 1 to 20, default 6) | `machine` |
| `load` | the 1-minute load average is not below `SQUAD_LOAD_MAX`, default 2 x the CPU count | new |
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

```yaml
apiVersion: squad/v1
kind: Squad
metadata:
  name: ai-core
spec:
  workers:
    max: 3          # 1 to 10; default 3
  cardsDir: cards   # default cards
  repos: [ai-core]  # default []
```

An unknown key, a wrong kind or apiVersion, or a value out of range is an error with its line:
`squad.yaml:7: unknown key spec.foo`. The parser reads a YAML subset: block maps, lists of plain values, `[a, b]`
lists, quotes and comments. Anchors, tags and multi-line strings are refused with their line.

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
