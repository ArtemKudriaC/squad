# ADR-0007: Config is spec-only resources with validate, plan and apply

- Status: Accepted
- Date: 2026-12-09 (recorded; the decision is older)

## Context

Limits (workers per project and machine, leases, retries, pipeline commands) change how squad behaves on a live
machine. An unreviewed edit, or a typo that is silently ignored, could start too many workers or none.

## Decision

Config files are Kubernetes-style resources: `apiVersion: squad/v1`, `kind`, `metadata.name`, `spec`
([config.md](../config.md)). The files hold spec only; squad writes what it observes into its state directory, so a
`status:` block is an error. `squad validate`, `plan`/`diff` and `apply` check, show and apply a change; the engine
reads only the applied snapshot, so an edited but unapplied file changes nothing. Unknown fields in a committed spec
are refused with file and line; unknown fields in status records are kept in place
([engine.md](../engine.md#model)).

## Consequences

- The owner sees every change before it takes effect, and `apply` writes a `config.applied` event.
- `squad config <project>` prints each effective value and its source.
- The YAML examples in `docs/config.md` are test fixtures, so the docs always parse.

## Alternatives considered

- Read the committed file on every pass: an edit would take effect mid-run with no review.
- Ignore unknown spec fields: a typo in a limit would silently use the default.
