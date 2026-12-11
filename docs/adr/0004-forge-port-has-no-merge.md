# ADR-0004: The Forge port has no merge method

- Status: Accepted, amended on 2026-12-10 by [ADR-0010](0010-squad-ship-merges-by-the-repos-rules.md)
- Date: 2026-12-09 (recorded; the decision is older)

## Context

squad runs coding agents that open pull requests on the owner's repos. A merge is the step that puts a change in
front of users; it must stay with the owner or with rules the owner set in the forge, never with an agent or a model
that squad runs.

## Decision

The Forge port, which workers, pipelines and the queue use, has `open_merge_request`, `state` and the read-only `review` (comments, for the
review loop), and no merge method. A blueprint can add a wait, never grant a merge; an AI review node is advisory only
([blueprint.md](../blueprint.md#human-gates)). A project may set every risk to `owner`.

The one merge path is the owner's own decision: `squad decide <id> approve` on a waiting pull request merges it
through the owner desk (`gh pr merge` or `glab mr merge`) only when the repo's owner is listed in `merge-policy.json`
(`personal_owners`). For any other repo the approval marks the pull request ready, and the forge's branch protection
and rules decide the merge.

## Consequences

- No card, pipeline, blueprint node or model can merge; only the owner's approval can, and only where
  `merge-policy.json` allows it.
- A card waits as `waits_owner` with its pull request URL; the owner merges in the forge and closes the card with
  `squad end <project> <key> complete`, or the forge reports the merge.
- Automatic merges, where wanted, are the forge's job (for example, merge when the pipeline passes).

## Alternatives considered

Not recorded.
