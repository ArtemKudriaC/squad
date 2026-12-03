# Engine (MVP core)

The MVP core that the queue and the worker launch build on. It runs on ai-core's state dir (`.claude/squad/`)
beside the Python `bin/squad`, so every file it writes is byte-equal to what Python writes.

## Crates

| crate | holds |
|---|---|
| `squad-core` | the model: card parsing (`card`), the worker-record fence (`fence`), `squad.yaml` (`config`), Python-style JSON (`json`), the `Store` and `Clock` ports and `Engine` |
| `squad-adapters` | `FileStore` (atomic write, flock), `SystemClock`, the Claude Code hook output of a lease |
| `squad-cli` | the `squad` binary: parse args, call one `Engine` method, print |

`squad-core` names no agent runner, forge, sandbox or ai-core path: `crates/squad-core/tests/purity.rs` checks its
source. No crate has a third-party dependency.

## Engine API

| call | does | Python source |
|---|---|---|
| `Engine::put_worker(p, key, data, expect)` | writes `workers/<key>.json` under `workers/<key>.json.lock` when every `expect` field still holds and the status move is in the graph; else `Refused` with Python's text and nothing written | `bin/squad_fence.py` `put` |
| `Engine::lease(p, key, payload, lease_sec)` | writes `leases/<key>.json` (`until` = now + lease, plus a `PreToolUse` Bash timeout up to 600 s); after a `PostToolUse` step it takes `news/<key>.md` and returns its words | `bin/squad` `lease` |
| `Engine::config(p)` | reads `<p>/squad.yaml`; a missing file gives the defaults | new |
| `Card::parse(text)` | `---\n(.*?)\n---\n(.*)`: front matter `key: value` lines (unknown keys kept, a repeated key keeps its last value) and the body | `bin/drain` `parse_card` |

## CLI

`squad lease <project> <key>` reads the hook event on stdin. It prints the `hookSpecificOutput` JSON when the card
has news, else nothing. The state root is `$SQUAD_ROOT/.claude/squad`. Without `SQUAD_ROOT`, it is the first `.claude/squad` above the binary
(as Python finds its repo), then above the current directory; with none, the run exits 1 and names `SQUAD_ROOT`. `SQUAD_LEASE_SEC`
overrides the 300 s lease.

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
