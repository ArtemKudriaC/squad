# ADR-0003: squad-core names no adapter; the world sits behind ports

- Status: Accepted
- Date: 2026-12-09 (recorded; the decision is older)

## Context

squad grew from a Python tool tied to one agent, one forge and one set of pipeline scripts. To run on other repos,
agents and forges, the engine's rules (fence, queue, leases, run ends) must not depend on any of them, and must be
testable without a real process, forge or clock.

## Decision

`squad-core` holds the model and the rules and talks to the world only through ports (traits). Adapters live in
`squad-adapters`; in-memory fakes of every port live in `squad-fakes`. `squad-core` names no agent runner, forge,
sandbox, tool path or absolute path, and depends on no other workspace crate. Target ports: Trigger, Executor,
AgentRunner, Verifier, Forge, Notifier, Store, Clock ([engine.md](../engine.md#plan-ports-and-adapters)).

## Consequences

- `crates/squad-core/tests/purity.rs` and `boundary.rs` fail a change that names an adapter in the core, or that
  makes the core depend on another crate.
- A new agent or forge is an adapter, or a `squad.adapter/v1` command, with no change to the core.
- Today's code still uses its first file-shaped ports (`Store`, `Load`, `Forge`, `Launch`, `Ops`); each subcommand
  moves to the target ports in its own card. Until then there are two sets of ports.

## Alternatives considered

Not recorded.
