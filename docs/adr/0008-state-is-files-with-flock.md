# ADR-0008: State is files under the state directory, written atomically under flock

- Status: Accepted
- Date: 2026-12-09 (recorded; the decision is older)

## Context

Several short processes (CLI calls, ticks, the watch, workers, the chief) and, during the move, the Python squad
change the same records. The owner must be able to read the state without a server.

## Decision

State lives in plain files: under `.claude/squad/<project>/` (workers, leases, queue, inbox, events) and in the
run folders `runs/<task_id>/` under the root. A write goes
to `<name>.<pid>.tmp`, is fsynced and renamed over the target; a record is changed under a BSD `flock` on its `.lock`
file, the same lock Python took. One writer per project holds `run.lock` for a tick; `slots.lock` guards the caps. The
fence checks every worker-record move by compare-and-set ([engine.md](../engine.md#byte-compatibility)).

## Consequences

- No database or daemon is needed; `cat` and `jq` read the state.
- Python and Rust writers exclude each other.
- One machine only: file locks do not span hosts.
- The target `Store` port (`get`, `put_if`, `append_event`, `list`, `lock`) allows another backend later.

## Alternatives considered

Not recorded.
