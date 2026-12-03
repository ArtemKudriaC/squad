# squad

Declarative software-factory engine: cards, workers, leases, adapters.

A Rust workspace with a generic core (squad-core) and adapters behind ports. Config is infrastructure as code:
Kubernetes-style resources with validate, plan/diff and apply. The plan lives in ai-core at
`reports/2026-12-03-squad-repo-plan.md`.

Run flow: [docs/blueprint.md](docs/blueprint.md), the blueprint-lite plan.

Event log, cost and budget: [docs/observability.md](docs/observability.md), the observability plan.

Engine, ports and the byte-compatibility rules: [docs/engine.md](docs/engine.md).
