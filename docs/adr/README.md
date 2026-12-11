# Architecture decision records

One file per decision, in the shape of [TEMPLATE.md](TEMPLATE.md). Why we keep them and the rules:
[ADR-0001](0001-record-architecture-decisions.md).

To add one: copy the template to `NNNN-<slug>.md` with the next number, set the status to Proposed, add a row below,
and send it in the pull request that makes the decision. An Accepted ADR is not edited; a new ADR supersedes it.

| ADR | decision | status |
|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions as ADRs in the repo | Accepted |
| [0002](0002-docs-as-code-arc42-c4-mermaid.md) | Docs as code: one-pager, arc42 with C4 diagrams in Mermaid, and ADRs | Accepted |
| [0003](0003-core-names-no-adapter.md) | squad-core names no adapter; the world sits behind ports | Accepted |
| [0004](0004-forge-port-has-no-merge.md) | The Forge port has no merge method | Accepted |
| [0005](0005-recorded-fixtures-are-the-oracle.md) | Recorded fixtures from the retired Python squad are the oracle | Accepted |
| [0006](0006-few-dependencies.md) | No third-party dependency in squad-core; one in squad-adapters | Accepted |
| [0007](0007-config-as-spec-resources.md) | Config is spec-only resources with validate, plan and apply | Accepted |
| [0008](0008-state-is-files-with-flock.md) | State is files under the state directory, written atomically under flock | Accepted |
| [0009](0009-squad-d-daemon-over-unix-socket.md) | squad-d serves the Engine API over a local Unix socket | Proposed |
| [0010](0010-squad-ship-merges-by-the-repos-rules.md) | `squad ship` merges a run when the repo's own merge rules allow it (amends 0004) | Accepted |
| [0011](0011-remote-squad-over-ssh-with-paired-devices.md) | A remote squad is reached over ssh, and each device is paired by its own key | Proposed |
