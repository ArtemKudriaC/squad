# squad architecture (arc42)

This file follows the 12 sections of the [arc42 template](https://arc42.org/overview). It is the spine of the
architecture docs: each section is short and links to the detailed doc that owns the facts. The diagrams follow the
[C4 model](https://c4model.com/) and are written in Mermaid ([ADR-0002](../adr/0002-docs-as-code-arc42-c4-mermaid.md)).
A box marked *planned* is not built yet.

## 1. Introduction and goals

squad is a declarative software-factory engine. The owner writes a task as a card; squad queues it, starts a worker
under a lease, verifies the result with the repo's tests and opens a pull request that waits for the owner. The
product view, users and goals are in the [one-pager](../product/one-pager.md).

### Quality goals

| priority | quality | what it means here |
|---|---|---|
| 1 | Safety | no worker, pipeline or model can merge; a merge needs the owner's approval, a repo's own `merge:` rules (`squad ship`) or the forge's own rules. |
| 2 | Correctness of state | a status move happens only along the fence's graph, by compare-and-set; a write is whole or absent. |
| 3 | Recoverability | a lost lease, a dead process or a slept host is found and the card is queued again or ended with a reason. |
| 4 | Replaceability | the agent, forge, sandbox, notifier and store sit behind ports; the core names none of them. |
| 5 | Compatibility | files are byte-equal to what the retired Python squad wrote, pinned by recorded fixtures. |

### Stakeholders

| who | expects |
|---|---|
| Owner | control of every merge, one place for open questions, limits that hold |
| Lead and coordinator (agent sessions for a project) | a CLI to read state, queue and end cards, ask the owner |
| Worker (agent session for one card) | a worktree, a brief, a lease hook, a way to record its end |
| Clients such as Agent Cockpit | stable read-only JSON (`squad status --json`, `squad needs-you --json`) |
| Contributors | one change per pull request, a test per behaviour, the rules in [CONTRIBUTING](../../CONTRIBUTING.md) |

## 2. Constraints

- Rust 1.89 or later (`File::lock`), one Cargo workspace, `publish = false`.
- macOS and Linux only; CI runs Linux on every push and macOS weekly and on dispatch.
- License `MIT OR Apache-2.0`; every dependency's license is listed in the README and checked by a test.
- No personal data in the repo: no home paths, no names from the maintainers' denylist (`open_source` test).
- `squad-core` has no third-party dependency and names no adapter ([ADR-0003](../adr/0003-core-names-no-adapter.md),
  [ADR-0006](../adr/0006-few-dependencies.md)).
- The recorded fixtures in `tests/py/`, `tests/board/` and `tests/contract/` are never edited
  ([ADR-0005](../adr/0005-recorded-fixtures-are-the-oracle.md)).

## 3. Context and scope

C4 level 1: squad and the people and systems around it.

```mermaid
flowchart TB
    owner["<b>Owner</b><br/>[Person]<br/>writes cards, answers questions, merges"]
    lead["<b>Lead / coordinator</b><br/>[Agent session]<br/>runs a project for the owner"]
    squad["<b>squad</b><br/>[Software system]<br/>queues cards, runs workers under leases,<br/>verifies and opens pull requests"]
    agent["<b>Coding agent</b><br/>[External system]<br/>Claude Code, claude -p"]
    repo["<b>Git repository</b><br/>[External system]<br/>the project's checkout and origin"]
    forge["<b>Forge</b><br/>[External system]<br/>GitHub or GitLab, via gh or glab"]
    svc["<b>Service manager</b><br/>[External system]<br/>launchd or systemd"]
    notify["<b>Notifier</b><br/>[External system]<br/>the owner's push command"]
    cockpit["<b>Agent Cockpit</b><br/>[External system]<br/>reads squad state"]

    owner -- "cards, squad.yaml, answers" --> squad
    lead -- "squad CLI" --> squad
    squad -- "starts a session per card" --> agent
    squad -- "worktree, branch, push" --> repo
    squad -- "opens pull requests, reads their state" --> forge
    owner -- "reviews and merges" --> forge
    svc -- "runs the jobs setup installs" --> squad
    squad -- "owner-needed pushes" --> notify
    cockpit -- "status --json, needs-you" --> squad
```

| neighbour | interface |
|---|---|
| Owner | cards (Markdown with front matter), `squad.yaml`, `machine.yaml`, `chief-rules.yaml`, the CLI ([config.md](../config.md)) |
| Coding agent | a process started by the worker; liveness through the lease hook and the session transcript |
| Forge | `gh` or `glab` in the built-in pipeline (also read only: a merge request's comments, for the review loop); a `squad.adapter/v1` command otherwise ([adapter.v1](../schemas/adapter.v1.md)) |
| A repo's own pipeline | run, verdict and ship commands and the files they exchange ([schemas](../schemas/)) |
| Service manager | unit files written by `squad setup` ([config.md](../config.md#squad-setup-plan-and-apply)) |

## 4. Solution strategy

| goal | approach | decision |
|---|---|---|
| Safety | the Forge port has no merge method; only the owner's `decide approve` merges, or `squad ship` for a repo whose `merge:` block allows it, else the forge's rules | [ADR-0004](../adr/0004-forge-port-has-no-merge.md), [ADR-0010](../adr/0010-squad-ship-merges-by-the-repos-rules.md) |
| Correctness of state | the fence: an allowed-moves graph and compare-and-set writes under a file lock | [ADR-0008](../adr/0008-state-is-files-with-flock.md) |
| Recoverability | leases with heartbeat, a reap step at the start of every tick | [engine.md](../engine.md#worker-launch) |
| Replaceability | ports and adapters; a pure core checked by tests | [ADR-0003](../adr/0003-core-names-no-adapter.md) |
| Compatibility | recorded fixtures replayed byte for byte | [ADR-0005](../adr/0005-recorded-fixtures-are-the-oracle.md) |
| Config you can review | spec-only resources with validate, plan and apply | [ADR-0007](../adr/0007-config-as-spec-resources.md) |

## 5. Building block view

### Level 2: containers

squad is one binary that runs as several short or long processes. They share the state directory, which is the only
place they meet.

```mermaid
flowchart TB
    owner["<b>Owner</b><br/>[Person]"]

    subgraph machine["One machine"]
        cli["<b>squad CLI</b><br/>[Rust binary]<br/>run, end, status, needs-you, answer,<br/>validate, plan, apply, setup, doctor"]
        watch["<b>squad watch / tick</b><br/>[Rust binary, one pass or --loop]<br/>reap, start queued cards, wake the lead"]
        chief["<b>squad chief</b><br/>[Rust binary, long-running]<br/>applies the owner's rules to open items;<br/>ask and send: a conversation with drafts"]
        worker["<b>Worker</b><br/>[Process]<br/>squad work, or the pipeline's worker"]
        agent["<b>Coding agent</b><br/>[Process]<br/>claude -p in the worktree"]
        state[("<b>State directory</b><br/>[Files]<br/>.claude/squad/&lt;project&gt;/: cards, workers,<br/>leases, queue, inbox, events; runs/ under the root")]
        daemon["<b>squad-d</b><br/>[planned]<br/>Engine API over a Unix socket"]
    end

    forge["<b>Forge</b><br/>[External]"]
    repo["<b>Git repository</b><br/>[External]"]

    owner --> cli
    cli -- "read / write under locks" --> state
    watch -- "read / write under locks" --> state
    chief -- "feed, chief.jsonl, chief/" --> state
    watch -- "starts" --> worker
    worker -- "starts" --> agent
    worker -- "record, lease, verdict" --> state
    agent -- "edits files" --> repo
    worker -- "push, pull request" --> forge
    watch -- "mr-states" --> forge
    daemon -. "would serve the same API" .-> state
```

### Level 3: components of the binary

The crates and their main modules. Details per module: [engine.md](../engine.md#crates).

```mermaid
flowchart LR
    subgraph cli["squad-cli"]
        main["main.rs<br/>argv, one Engine call, print"]
    end
    subgraph core["squad-core (no third-party deps)"]
        api["api<br/>one method per subcommand"]
        engine["engine<br/>Engine, Store, Clock"]
        card["card<br/>front matter + body"]
        fence["fence<br/>allowed status moves"]
        queue["queue<br/>blockers, start order, tick"]
        result["result<br/>run ends, outcome labels"]
        wake["wake<br/>owner / lead / routine"]
        chiefm["chief, owner, feed<br/>chief rules, owner queue, needs-you"]
        config["config, schema<br/>spec checks"]
        ports["ports<br/>target traits"]
    end
    subgraph adapters["squad-adapters"]
        yaml["yaml<br/>serde-saphyr"]
        files["FileStore, SystemClock"]
        builtin["builtin<br/>the built-in pipeline"]
        services["services, setup, doctor<br/>launchd / systemd"]
        lead["lead, desk, board, gaps"]
    end
    subgraph fakes["squad-fakes (tests only)"]
        mem["in-memory fakes of every port"]
    end

    main --> core
    main --> adapters
    adapters -- "implement" --> ports
    fakes -- "implement" --> ports
```

`squad-core` depends on no other crate of the workspace; `crates/squad-core/tests/boundary.rs` checks this. The
components inside `squad-core` are its modules; their calls to each other are not drawn.

## 6. Runtime view

### A card runs to a pull request (built-in pipeline)

```mermaid
sequenceDiagram
    actor Owner
    participant CLI as squad CLI
    participant State as State directory
    participant Tick as squad tick / watch
    participant Work as squad work
    participant Agent as claude -p
    participant Forge as gh / glab

    Owner->>CLI: squad run myapp hello
    CLI->>State: start now, or queue with its blocker
    Tick->>State: reap, then judge each queued card
    Tick->>State: reserve workers/hello.json (compare-and-set)
    Tick->>Work: start in its own process group
    Work->>Work: git worktree on squad/{task_id}
    Work->>Agent: card title and body as the prompt
    Agent-->>Work: edited files
    Work->>Work: spec.test.command
    Work->>State: runs/{task_id}/verdict.json
    Work->>Forge: push, open pull request
    Work->>State: SHIPPED.json, record waits_owner
    Tick-->>Owner: push through spec.notify.command
    Owner->>Forge: review and merge
    Owner->>CLI: squad end myapp hello complete
```

The full flow and every end state: [config.md](../config.md#pipeline-builtin-a-repo-with-no-other-tooling).

### A worker loses its lease

```mermaid
sequenceDiagram
    participant Tick as squad tick
    participant State as State directory
    participant Worker

    Tick->>State: read leases/{key}.json
    alt lease expired and no sign of life
        Tick->>State: record stopping
        Tick->>Worker: SIGTERM to the process group
        Tick->>State: record interrupted, then queued (hold lease)
        Tick->>State: thread events lease_lost, outcome release
    else worker still works without tool calls
        Tick->>State: renew the lease (by heartbeat)
    end
```

Rules for a dead process, restarts and a slept host: [engine.md](../engine.md#worker-launch).

## 7. Deployment view

squad runs on one macOS or Linux machine. `squad setup` writes launchd or systemd units for the jobs it installs
(the built-in list has one, `squad revive` at login; a project lists more in its `jobs.yaml`); `machine.yaml` sets
the machine-wide caps and schedules. Each project's state lives under
its own `.claude/squad/<project>/` directory next to its checkout.

```mermaid
flowchart TB
    subgraph host["Developer machine (macOS or Linux)"]
        svc["launchd / systemd units<br/>from squad setup"]
        bin["squad binary<br/>cargo install"]
        mcfg["machine.yaml<br/>~/.config/squad/"]
        subgraph checkout["Project checkout"]
            sq[".claude/squad/&lt;project&gt;/<br/>squad.yaml, cards, state"]
            wt["runs/&lt;task_id&gt;/worktree<br/>(under the root)"]
        end
    end
    forge["GitHub / GitLab"]

    svc --> bin
    bin --> mcfg
    bin --> sq
    bin --> wt
    wt -- "git push" --> forge
```

## 8. Crosscutting concepts

| concept | summary | details |
|---|---|---|
| Fence | every worker-record write names what it expects; a move outside the status graph is refused and writes nothing | [engine.md](../engine.md#engine-api) |
| Lease and heartbeat | a worker holds its card until a time; the lease hook renews it; signs of life extend it up to a cap | [engine.md](../engine.md#worker-launch) |
| Queue blockers | each queued card has one blocker kind (`after`, `touches`, `slots`, `machine`, `load`, `week`, ...); one blocked card never holds the rest | [engine.md](../engine.md#queue) |
| Run ends and outcome labels | `failed`, `unmet`, `verified` from the verdict; a label from files on disk, never from the worker's prose | [engine.md](../engine.md#run-ends) |
| Event wake | code, not a model, sorts finished cards into owner-needed, lead-needed and routine | [engine.md](../engine.md#event-wake) |
| Needs-you feed | one append-only file of owner questions; the chief may fix only what its rules list | [engine.md](../engine.md#needs-you-feed) |
| Config as code | spec-only resources; the engine reads the applied snapshot, never an unapplied edit | [config.md](../config.md) |
| Namespaces | a project reads and writes only its own directory, except the cross-project touches index | [engine.md](../engine.md#namespaces) |
| Secrets | references per project (`env:NAME`, never a value); the planned Executor port injects values at run time and refuses a forge credential | [engine.md](../engine.md#namespaces) |
| Schemas | versioned files and requests between squad and a pipeline | [schemas/](../schemas/) |
| Testing | in-memory fakes per port, contract tests, recorded fixtures as the oracle, doc blocks parsed as fixtures | [CONTRIBUTING](../../CONTRIBUTING.md) |

## 9. Architecture decisions

The decisions are ADRs in [docs/adr/](../adr/), one file each, listed in its [index](../adr/README.md).

## 10. Quality requirements

| quality | scenario | expected response |
|---|---|---|
| Safety | a worker, a pipeline or a model tries to merge | it cannot: the Forge port has no merge method; only the owner's `decide approve` or `squad ship` under the repo's `merge:` rules merges |
| Correctness | two ticks run at once on one project | `run.lock` then `slots.lock`; no cap is passed twice |
| Correctness | a worker writes its end after the reaper requeued the card | the fence refuses the stale attempt (exit 3), nothing is written |
| Recoverability | the worker process dies mid-run | the next tick ends or requeues it with a reason; a resume continues the session up to 3 times |
| Recoverability | the laptop sleeps for an hour | leases move by the slept gap; no worker is killed for it |
| Replaceability | a new forge | a `squad.adapter/v1` command; no change to `squad-core` |
| Usability | a new repo | the README quick start reaches a pull request in about 5 minutes |

## 11. Risks and technical debt

- **Two port sets.** The running code uses the first file-shaped ports (`Store`, `Load`, `Forge`, `Launch`, `Ops`;
  `Launch::signed_out` says when the agent's login is gone, so the queue holds every card instead of starting workers that die);
  the target traits in `squad_core::ports` replace them one subcommand at a time.
- **Partial port.** Subcommands not yet ported exit 2 with `not supported by this binary`.
- **The built-in pipeline does not see the merge.** The owner closes the card with `squad end`.
- **Plans without code.** Blueprints, the event log and budgets, and `squad-d` are documented, not built.
- **Diagram drift.** Mermaid diagrams are hand-written; a change to crates or processes must update section 5 in the
  same pull request ([ADR-0002](../adr/0002-docs-as-code-arc42-c4-mermaid.md)).

## 12. Glossary

| term | meaning |
|---|---|
| Card | one task: a Markdown file with front matter (`title`, `repo`, `after`, `touches`, `priority`, ...) |
| Project | a namespace: `.claude/squad/<project>/` with its `squad.yaml`, cards and state |
| Worker | the process that runs one attempt of a card; also its record `workers/<key>.json` |
| Lease | a worker's claim on its card until a time, renewed by the lease hook or a heartbeat |
| Fence | the rules for moving a worker record from one status to another |
| Tick | one pass over the queue: reap, then start what may start |
| Watch | the scheduled observer: tick, forge read, event wake, gap pass |
| Reap | the step that finds expired leases and dead processes |
| Verdict | `runs/<task_id>/verdict.json`: the criteria and the overall result of a run |
| Pipeline | the commands that run, verify and ship a card: built-in, default, or a repo's own |
| Owner | the human who answers questions and merges |
| Lead | an agent session that runs a project for the owner and reads its `inbox/` |
| Coordinator | a one-off agent session started when a batch ends with lead-needed cards |
| Chief | a process that applies the owner's `chief-rules.yaml` to open needs-you items |
| task_id | the run folder name, `<key>-<dispatch>` |
| dispatch, attempt | the identity of one start of a card; the fence checks both |
