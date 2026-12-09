# squad

Declarative software-factory engine: cards, workers, leases, adapters.

You write a task as a **card** (a Markdown file). squad starts a **worker** for it, runs your tests, and opens a pull
request when they pass. Config is infrastructure as code: Kubernetes-style resources with validate, plan/diff and
apply.

A Rust workspace with a generic core (`squad-core`) and adapters behind ports (`squad-adapters`). The `squad` binary
is in `squad-cli`.

## Quick start

This runs one card end to end on your own repo with the built-in pipeline. It takes about 5 minutes.

You need:

- macOS or Linux, `git`, and Rust 1.89 or later (`rustup`);
- the `claude` CLI (Claude Code), logged in: the built-in worker runs `claude -p` with the card as the prompt;
- `gh` (GitHub) or `glab` (GitLab), logged in: squad opens the pull request with it;
- a git checkout of your repo with an `origin` remote you can push to.

**1. Install the binary.**

```sh
cargo install --git https://github.com/ArtemKudriaC/squad squad-cli
squad 2>&1 | head -1   # prints the usage line
```

**2. Describe the project.** In the root of your checkout (here the folder is `myapp`; use your folder's name):

```sh
cd myapp
mkdir -p .claude/squad/myapp/cards
cat > .claude/squad/myapp/squad.yaml <<'EOF'
apiVersion: squad/v1
kind: Squad
metadata:
  name: myapp
spec:
  pipeline: builtin
  repos: [myapp]
  test:
    command: [sh, -c, "test -f HELLO.md"]   # your real test command; exit 0 passes the card
EOF
squad apply myapp
```

`squad setup` writes the same file for you when you prefer questions to a heredoc.

**3. Write a card.**

```sh
cat > .claude/squad/myapp/cards/hello.md <<'EOF'
---
title: Add HELLO.md
repo: myapp
---
Add a file HELLO.md at the repo root with one line: "Hello from squad".
EOF
```

**4. Run it and watch.**

```sh
squad run myapp hello
squad status myapp
tail -f .claude/squad/myapp/logs/hello.worker.log
```

The worker makes a git worktree on a new branch `squad/<task_id>`, runs the agent, runs `spec.test.command`, writes
`runs/<task_id>/verdict.json`, pushes the branch and opens a pull request. The card then waits for you
(`waits_owner`, with the pull request URL in `squad status`). After you merge it, close the card:

```sh
squad end myapp hello complete
```

If the test fails, the card ends `unmet` and the verdict holds the last lines of the test output. The full flow,
every end state and its reason: [docs/config.md](docs/config.md#pipeline-builtin-a-repo-with-no-other-tooling).

## Docs

Start at [docs/README.md](docs/README.md): the product [one-pager](docs/product/one-pager.md), the architecture in
[arc42](docs/architecture/arc42.md) with C4 diagrams, and the [decision records](docs/adr/README.md).

- [docs/config.md](docs/config.md): `squad.yaml`, `machine.yaml`, the pipeline block and the built-in pipeline.
- [docs/engine.md](docs/engine.md): the engine, its ports and the command surface.
- [docs/blueprint.md](docs/blueprint.md): the run flow plan.
- [docs/observability.md](docs/observability.md): the event log, cost and budget plan.
- [docs/schemas/](docs/schemas/): the versioned files and requests a pipeline exchanges with squad.
- [docs/integrations/](docs/integrations/): pipelines other than the built-in one.

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md) and [CHANGELOG.md](CHANGELOG.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option
(`MIT OR Apache-2.0`). Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion
in this work, as defined in the Apache-2.0 license, is dual licensed as above, without any additional terms or
conditions.

## Dependency licenses

Every third-party crate in `Cargo.lock`, with the license its manifest declares. A test
(`crates/squad-cli/tests/open_source.rs`) fails when `Cargo.lock` names a crate or version this table does not.

| crate | version | license |
|---|---|---|
| annotate-snippets | 0.12.18 | MIT OR Apache-2.0 |
| anstyle | 1.0.15 | MIT OR Apache-2.0 |
| arraydeque | 0.5.1 | MIT/Apache-2.0 |
| autocfg | 1.5.1 | Apache-2.0 OR MIT |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| core_detect | 1.0.0 | MIT/Apache-2.0 |
| encoding_rs | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause |
| encoding_rs_io | 0.1.8 | MIT OR Apache-2.0 |
| granit-parser | 2.2.0 | MIT OR Apache-2.0 |
| memchr | 2.8.3 | Unlicense OR MIT |
| multiversion_no_op | 1.0.0 | Apache-2.0 OR MIT |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| rustversion | 1.0.23 | MIT OR Apache-2.0 |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 |
| serde-saphyr | 2.2.0 | MIT OR Apache-2.0 |
| serde_core | 1.0.229 | MIT OR Apache-2.0 |
| serde_derive | 1.0.229 | MIT OR Apache-2.0 |
| simdutf8 | 0.1.5 | MIT OR Apache-2.0 |
| smallvec | 1.16.6 | MIT OR Apache-2.0 |
| syn | 3.0.10 | MIT OR Apache-2.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| unicode-width | 0.2.3 | MIT OR Apache-2.0 |
