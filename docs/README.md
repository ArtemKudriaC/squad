# squad docs

All docs are Markdown in this repo and change in the same pull request as the code
([ADR-0002](adr/0002-docs-as-code-arc42-c4-mermaid.md)). Three formats answer three questions:

| question | read | format |
|---|---|---|
| What is squad for, and for whom? | [product/one-pager.md](product/one-pager.md) | one-pager (short PRD); [template](product/TEMPLATE.md) |
| How is it built? | [architecture/arc42.md](architecture/arc42.md) | arc42 with C4 diagrams in Mermaid |
| Why is it built this way? | [adr/](adr/README.md) | architecture decision records; [template](adr/TEMPLATE.md) |

The reference docs hold the details that arc42 links to:

- [config.md](config.md): `squad.yaml`, `machine.yaml`, `chief-rules.yaml`, the pipeline block and the built-in
  pipeline.
- [engine.md](engine.md): the engine, its ports and the command surface.
- [harness.md](harness.md): the contract a worker program keeps, and `squad harness check`.
- [blueprint.md](blueprint.md): the run flow plan (not built).
- [observability.md](observability.md): the event log, cost and budget plan (not built).
- [schemas/](schemas/): the versioned files and requests a pipeline exchanges with squad.
- [integrations/](integrations/): pipelines other than the built-in one.

When to write what:

- A feature that changes what a user can do: a one-pager in `docs/product/`.
- A change to crates, processes, ports or their interfaces: update arc42, section 5 or 6, in the same pull request.
- A choice with trade-offs that a later reader would question: an ADR.
