# ADR-0001: Record architecture decisions as ADRs in the repo

- Status: Accepted
- Date: 2026-12-09

## Context

squad's design choices were written down across `docs/engine.md`, `docs/config.md` and `CONTRIBUTING.md`, mixed with
reference material. A reader could find what squad does, but not easily why, which options lost, or whether a choice
still holds.

## Decision

Each significant architecture decision gets one Markdown file in `docs/adr/`, numbered `NNNN-<slug>.md`, in the shape
of [TEMPLATE.md](TEMPLATE.md) (after Michael Nygard's ADR format). The [index](README.md) lists every ADR with its
status.

- An ADR is immutable once Accepted. A changed decision is a new ADR that supersedes the old one; the old one only
  gets its status line updated.
- Decisions taken before this ADR are recorded with today's date and say in their context that they are older.
- A pull request that makes a decision of this kind adds its ADR in the same pull request.

## Consequences

- The "why" of the design has one place, and reviewers can ask for an ADR.
- Reference docs (`engine.md`, `config.md`) keep describing what squad does and link to ADRs for why.
- Someone has to notice when a change needs an ADR; CONTRIBUTING.md names the rule.

## Alternatives considered

- Keep rationale inside the reference docs: it gets edited away as behaviour changes, and the lost options vanish.
- Issues or chat threads: not versioned with the code, and not reachable offline.
