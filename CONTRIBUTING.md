# Contributing to squad

Thank you for your help. This file says how to build, test and send a change.

## Build and test

You need Rust 1.89 or later. All commands run from the repo root.

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same steps on macOS and Linux (`.github/workflows/ci.yml`). A pull request merges only when CI is green.

## Rules for a change

- **One change per pull request.** Give it a title in the Conventional Commits form, for example
  `fix(queue): ...` or `feat(cli): ...`.
- **Every changed behaviour has a test.** Put a new test in the crate it covers, under `crates/<crate>/tests/`.
- **`squad-core` names no adapter.** It names no agent runner, forge, sandbox or tool path. Put adapter code in
  `squad-adapters` behind a port. `crates/squad-core/tests/purity.rs` and `boundary.rs` check this.
- **Do not edit the recorded fixtures** in `tests/contract/`. They pin the byte-exact output of each command. A red
  fixture is a bug in the Rust code.
- **No personal data in the repo.** No home path (`/Users/<name>`, `/home/<name>`), no machine or person names.
  `cargo test -p squad-cli --test open_source` checks this. Maintainers also run it with
  `SQUAD_DENYLIST=<a file of words, one per line>`, which fails on any word in that file.
- **The architecture changes only with the maintainer's approval.** The crates and what each may depend on, the
  ports, the state files and their locks, the thin CLI and every accepted [ADR](docs/adr/README.md) are the
  architecture ([arc42](docs/architecture/arc42.md)). A change that moves one of them, or loosens a test that guards
  them (`purity.rs`, `boundary.rs`, `thin.rs`, the recorded fixtures), starts as an ADR with status `proposed` in its
  own pull request and waits for the maintainer to accept it before any code follows. Building inside the existing
  shape needs no approval.
- **A feature is switched in YAML.** Anything that runs by itself, calls a model, talks to a forge or changes what an
  agent is told gets a key in `squad.yaml` (per project) or `machine.yaml` (per machine), with a default and a line in
  [docs/config.md](docs/config.md), so a setup can be light or full by editing a file. A command that only reads or
  writes when someone runs it needs no key. No new environment switch: `cargo test -p squad-cli --test open_source`
  fails on a new `SQUAD_*` name in the code.
- **Docs change with the code** ([docs/README.md](docs/README.md)). A change to crates, processes, ports or their
  interfaces updates [arc42](docs/architecture/arc42.md) and its diagrams. A decision with trade-offs adds an
  [ADR](docs/adr/README.md) in the same pull request.
- **A new dependency** needs a reason in the pull request, and its license goes into the README table. The
  open_source test fails when `Cargo.lock` names a crate the table does not.

## Changelog

Add one line under `## Unreleased` in `CHANGELOG.md` for a change a user can see.

## License of contributions

squad is licensed `MIT OR Apache-2.0`. Unless you explicitly state otherwise, any contribution you intentionally
submit for inclusion in this work, as defined in the Apache-2.0 license, is dual licensed as above, without any
additional terms or conditions.
