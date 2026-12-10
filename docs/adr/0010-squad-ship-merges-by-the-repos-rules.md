# ADR-0010: squad ship merges a run when the repo's own merge rules allow it

- Status: Accepted (amends [ADR-0004](0004-forge-port-has-no-merge.md); the rest of ADR-0004 still holds)
- Date: 2026-12-10

## Context

[ADR-0004](0004-forge-port-has-no-merge.md) kept every merge with the owner: the Forge port has no merge method, and
the owner's approval was the one merge path. A repo whose owner trusts small, green changes had to merge each one by
hand, or leave it to the forge's own rules. Commit 6dfda60 added a merge step to `squad ship`.

## Decision

The Forge port still has no merge method, and no worker, pipeline, blueprint node or model merges. The one thing that
changes: `squad ship <project> <task_id>` merges a run's merge request when the repo has opted in. The opt-in is a
`merge:` block in `<state>/<project>/repos/<repo>.yaml`; with no block, squad merges nothing and the request waits for
the owner as before. The rules are in [config.md](../config.md#merge-rules-when-squad-ship-merges-by-itself) and the
order squad checks them in is in [engine.md](../engine.md#worker-launch):

- the verdict is `met`;
- the origin's namespace is in `merge.owners` (a company namespace is never listed);
- no changed file matches `merge.hold`;
- the run's risk is at most `merge.max_risk` (default `low`);
- CI on the shipped commit passes, within `merge.ci_timeout_s`.

The first rule that fails holds the merge. `SHIPPED.json` records `merge_state` and `merge_why`. The merge itself
goes through the forge adapter or `gh` / `glab`, pinned to the shipped commit. The owner's `squad decide approve`
is unchanged.

## Consequences

- A repo opts in by writing its own rules; the owner keeps the merge everywhere else.
- A harness still never merges; only `squad ship` does ([harness.md](../harness.md)).
- The built-in worker opens its own pull request and does not hand shipping to `squad ship`, so its cards still wait
  for the owner (`squad end <project> <key> complete` after the merge).
- `crates/squad-cli/tests/ship.rs` holds each rule.

## Alternatives considered

- Leave all merging to the forge's own rules: the forge cannot read squad's verdict, risk or hold list.
- Merge for any repo by default: a repo that never opted in would merge without its owner.
