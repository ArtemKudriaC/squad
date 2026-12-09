# ADR-0006: No third-party dependency in squad-core; one in squad-adapters

- Status: Accepted
- Date: 2026-12-09 (recorded; the decision is older)

## Context

squad's needs are narrow: parse one YAML subset, write Python-shaped JSON, parse a fixed CLI, and (in the daemon
plan) serve a local socket. Every dependency's license must be listed in the README.

## Decision

`squad-core` has no third-party dependency. `squad-adapters` has one, serde-saphyr, to read `squad.yaml`. The usual
crates stay out, each for a written reason ([engine.md](../engine.md#dependencies)): `clap` (the CLI must match
Python's argv and usage text), `serde_json` (it does not write Python's bytes), `anyhow`/`thiserror` (small error
enums are enough), an async runtime (threads and a Unix socket are enough). A new dependency needs a reason in its pull
request and a row in the README license table.

## Consequences

- `crates/squad-cli/tests/open_source.rs` fails when `Cargo.lock` names a crate the README table does not.
- `crates/squad-core/tests/boundary.rs` checks that `cargo tree -p squad-core` is squad-core alone.
- More hand-written code (argv parsing, JSON writer) to own and test.

## Alternatives considered

- serde_yaml for YAML: archived. yaml_serde: fewer downloads and older releases on 2026-12-04.
