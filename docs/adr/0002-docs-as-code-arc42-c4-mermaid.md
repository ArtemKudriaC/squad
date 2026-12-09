# ADR-0002: Docs as code: one-pager, arc42 with C4 diagrams in Mermaid, and ADRs

- Status: Accepted
- Date: 2026-12-09

## Context

The docs answered "how does it work" in depth, but had no short product view, no overview of the architecture and no
diagrams. Three kinds of reader need three kinds of document: what squad is for, how it is built, and why it is built
that way.

## Decision

All docs are Markdown in this repo, reviewed in pull requests like code, in three formats:

| question | format | where |
|---|---|---|
| What and for whom | one-pager (a short PRD) | `docs/product/` |
| How it is built | arc42, one file with the 12 sections; diagrams after the C4 model | `docs/architecture/arc42.md` |
| Why | ADRs | `docs/adr/` |

Diagrams are Mermaid code blocks inside the Markdown: C4 levels 1 to 3 as `flowchart` with C4 labels
(`[Person]`, `[Software system]`, `[Container]`), runtime views as `sequenceDiagram`. The detailed reference docs
(`engine.md`, `config.md`, `schemas/`) stay where they are; arc42 links to them and does not copy them.

## Consequences

- GitHub and GitLab render the diagrams with no build step, no extra tool and no dependency in the repo.
- Diagrams are hand-written views with no shared model, so they can drift: a change to the crates, the processes or
  their interfaces updates arc42 section 5 in the same pull request.
- Mermaid's `flowchart` is used instead of its experimental `C4Context` syntax, whose layout and rendering vary.

## Alternatives considered

- **Structurizr DSL**: one model, many consistent views. Lost because it needs a separate renderer (Java or a
  container) to see any diagram, and squad's architecture is small enough to keep consistent by hand. Revisit when
  diagrams start to drift in review.
- **Mermaid `C4Context` / `C4Container`**: the C4 notation built in, but still experimental, with poor automatic
  layout.
- **Images (draw.io, PNG)**: not diffable, and they drift silently.
