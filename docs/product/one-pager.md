# squad: product one-pager

Status: draft for the owner to review. Facts come from the README and the engine docs; every item marked
**open question** still needs the owner's answer.

## Problem

A coding agent can write a change, but running many of them over real repos needs more than a prompt. Someone has to
decide which task starts and when, keep the machine and each project under a limit, notice a worker that died or
went quiet, check the result with the repo's own tests, open a pull request, and keep a human in charge of the merge.
Done by hand, this is slow and easy to get wrong; done by a script, it hides state that the owner then cannot see.

## Users

| who | needs |
|---|---|
| The owner: a developer who runs coding agents on their own repos | write a task once, get a reviewed pull request, stay the only one who merges |
| Agent sessions that work for the owner (the lead and the coordinator of a project) | read the state, queue and end cards, ask the owner a question |
| Tools that show squad's state, such as Agent Cockpit | a stable, read-only JSON view (`squad status --json`) |

**Open question:** who else is a target user: teams, or only one owner per machine?

## Solution

squad is a declarative engine for a small software factory. The owner writes a task as a **card**, a Markdown file.
squad queues it, starts a **worker** for it under a **lease**, runs the repo's tests, writes a verdict and opens a pull
request when the tests pass. The card then waits for the owner. Config is infrastructure as code: Kubernetes-style
resources with `validate`, `plan`/`diff` and `apply`.

A repo needs only a `squad.yaml` and its cards (`pipeline: builtin`). A repo that has its own tooling plugs in its run,
verdict and ship commands (`spec.pipeline`), which exchange files in versioned schemas.

## Goals

- **The owner keeps the merge.** Workers and pipelines open pull requests and cannot merge. squad merges only on the owner's approval (`squad decide <id> approve`), and only for repos the owner lists
  in `merge-policy.json`, or when `squad ship` finds that a repo's own `merge:` rules, which the owner wrote, allow it
  (green CI, low risk, no held files, an owner's namespace); otherwise the forge's own rules merge.
  See [ADR-0004](../adr/0004-forge-port-has-no-merge.md) and [ADR-0010](../adr/0010-squad-ship-merges-by-the-repos-rules.md).
- **Nothing runs out of bounds.** Limits per project and per machine (workers, load, weekly starts) gate every start.
- **State is visible and recoverable.** Every record is a file the owner can read; a dead or quiet worker is found,
  stopped and queued again.
- **No lock-in.** The agent, the forge, the sandbox and the notifier sit behind ports.
- **Five minutes to the first pull request** on a bare repo (README quick start).

**Open question:** which measurable targets define success (for example, share of cards that end in a merged pull
request, owner minutes per card, mean time from card to pull request)?

## Non-goals

- A merge without the owner's rules. No card, pipeline or blueprint node can merge or grant a merge; only the owner's approval or a repo's own `merge:` block can.
- A general workflow engine. The blueprint plan allows two node kinds only ([blueprint.md](../blueprint.md)).

## Scope today

| in | planned, not built |
|---|---|
| cards, queue, tick, watch, leases, reap and restart | blueprints as config ([blueprint.md](../blueprint.md)) |
| built-in pipeline: worktree, agent, test, verdict, pull request | event log, cost and budget ([observability.md](../observability.md)) |
| `spec.pipeline` for a repo's own commands | the `squad-d` daemon and its socket |
| config as code: `validate`, `plan`, `diff`, `apply`, `setup`, `doctor` | the target ports for every subcommand ([engine.md](../engine.md#plan-ports-and-adapters)) |
| the needs-you feed and the chief | |

## Risks

- The agent writes poor changes that still pass weak tests. Mitigation: the verdict names each criterion, and the
  owner reviews every pull request.
- The port from the Python squad is partial: unported subcommands exit 2. Mitigation: the recorded fixtures pin the
  behaviour that is ported ([ADR-0005](../adr/0005-recorded-fixtures-are-the-oracle.md)).
- The built-in pipeline does not see the merge; the owner ends the card by hand (`squad end`).

**Open questions for the owner:**

1. Release plan: what does 0.1.0 need beyond today's scope?
2. Success metrics and their targets (see Goals).
3. Target users beyond one owner per machine (see Users).
4. Is a hosted or multi-machine squad a non-goal? Today squad runs on one machine, and the `squad-d` daemon is a
   plan ([ADR-0009](../adr/0009-squad-d-daemon-over-unix-socket.md)).
