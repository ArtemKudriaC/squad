# ADR-0005: Recorded fixtures from the retired Python squad are the oracle

- Status: Accepted
- Date: 2026-12-09 (recorded; the decision is older)

## Context

squad is a Rust rewrite of a Python tool that wrote the same state files. During the move, Python and Rust writers ran
on the same state directory, and clients (such as Agent Cockpit) read its JSON. Any difference in bytes, key order or
exit codes would break them.

## Decision

Rust writes the files byte-equal to Python: JSON as `json.dumps(..., ensure_ascii=False, indent=1)` with keys in order,
UTC timestamps `%Y-%m-%dT%H:%M:%SZ`, the same lock files and the same atomic rename
([engine.md](../engine.md#byte-compatibility)). The fixtures in `tests/py/`, `tests/board/` and `tests/contract/` were
recorded once from the Python squad; tests replay them byte for byte. They are never re-recorded or edited: a red
fixture is a bug in the Rust code.

## Consequences

- Behaviour is pinned exactly, including exit codes and error text.
- squad writes JSON with its own `squad_core::json`, not serde_json ([ADR-0006](0006-few-dependencies.md)).

## Alternatives considered

Not recorded.
