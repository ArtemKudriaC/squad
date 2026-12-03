# Blueprint-lite (plan, not implemented)

A blueprint says how one card becomes a merge request. It is a small state machine: each node is a deterministic
command or an agent session, and the outcome of a node picks the next edge. Config, not code, sets the gates and the
CI-round limit. No code implements this yet, on purpose (see [What stays out](#what-stays-out)).

Earlier plan: ai-core
[`docs/squad-plan.md`](https://github.com/ArtemKudriaC/ai-core/blob/7fdd3008cb71711997f3c0da971f477f62927861/docs/squad-plan.md).

Prior work this follows:

- Stripe, Minions ([part 1](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents),
  [part 2](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents-part-2)): blueprints mix
  deterministic nodes (lint, push) with agent nodes (implement, fix CI failures); lint runs locally before the push;
  one CI round, at most two, then a human.
- Cloudflare: CI as durable steps with retries ([CI on Workflows](https://blog.cloudflare.com/ci-workflows/)), and an
  orchestrator around a coding agent for review ([AI code review](https://blog.cloudflare.com/ai-code-review)).
- Warp, Oz ([launch post](https://www.warp.dev/blog/oz-orchestration-platform-cloud-agents)): a trigger starts a
  cloud agent task that the orchestration layer creates and tracks.

## Node kinds

Only two kinds exist.

| kind | does | in | out |
|------|------|----|-----|
| `deterministic` | runs one command through the Executor: lint, tests, push, open a merge request | argv, env, the run dir | exit code, plus an optional JSON object on stdout |
| `agent` | one AgentRunner session: implement, fix failures, review | a spec (prompt and files) | a result JSON object the session writes |

Outcome of a deterministic node: exit 0 is `pass`, any other exit is `fail`, unless the JSON says
`{"outcome": "needs_owner", "reason": "..."}`. An agent node takes its outcome from its result JSON; no result is `fail`.

## Transitions

- `end` and `owner` are the two terminal states: the run is over, or it waits for the owner.
- Edges are keyed by outcome: `pass`, `fail`, `needs_owner`, `limit`. A missing `fail` edge ends the run `failed`; a
  missing `needs_owner` or `limit` edge ends it waiting for the owner.
- `retries: N` on a node bounds how often it runs again in one run: on its own `fail`, and when an edge leads back
  to it. Past N, the engine does not start it again: the node whose edge led back takes its own `limit` edge
  instead (in the default blueprint, `evidence` takes `limit: owner` after `implement` ran 5 more times).
- The engine emits `limit` when a counter runs out: a node's retries, the CI rounds, or the run's attempts.
- One attempt counter per card, shared with the fence: a failed run counts as one failure toward `maxFailures`. At the
  limit the card goes to the owner, not to a new attempt.
- `local: true` marks a deterministic node that runs on the worker's machine before any push.

## Human gates

Gates are config on a node (`gate: owner`), never code in the engine:

- spec or plan approval, only when the card asks for it (`approve: plan`);
- a question to the owner: any node's `needs_owner` outcome parks the run until the owner answers;
- merge approval: the last gate before the merge.

An AI review node is advisory. Its own result picks no `fail` edge and never grants a merge. A deterministic node may
read its answer as one input, and that node's arithmetic decides.

Merge permission stays in the forge, outside blueprints: branch protection, and the client's merge policy file
(ai-core `merge-policy.json`).
A blueprint can only add a wait; it can never permit a merge the forge refuses.

## CI-round limit

- `spec.ci.maxRounds`: full CI rounds per run. Default 1, at most 2; validate rejects a higher value.
- One round is: push, wait for CI, and on red one agent fix node. After the last round, a red CI is `limit` and goes
  to the owner.
- A fast local lint and test node always runs before the first push. It is not counted as a CI round.

## Default blueprint

ai-core's flow today, as one resource. Only the `run:` commands name ai-core; the engine sees argv.

```yaml
apiVersion: squad/v1
kind: Blueprint
metadata:
  name: default
spec:
  ci:
    maxRounds: 1
  start: claim
  nodes:
    claim:
      kind: deterministic
      run: [bin/drain, --card, "{card}", --name, "{key}"]
      edges: {pass: contract, fail: end}
    contract:
      kind: agent
      spec: "/task {repo}: {card} (steps 1 to 4: done_condition and a red check)"
      edges: {pass: implement, needs_owner: owner}
    implement:
      kind: agent
      spec: "/task step 5: implement in the worktree, scoped tests"
      retries: 5
      edges: {pass: review, fail: end}
    review:
      kind: agent
      advisory: true
      spec: "adversarial-review of the uncommitted diff"
      edges: {pass: evidence}
    evidence:
      kind: deterministic
      local: true
      run: [bin/evidence, "{repo}", "{task_id}"]
      edges: {pass: verdict, fail: implement, limit: owner}
    verdict:
      kind: deterministic
      run: [bin/verdict-json, "{task_id}"]
      edges: {pass: ship, fail: end}
    ship:
      kind: deterministic
      run: [bin/ship-run, "{repo}", "{task_id}"]
      gate: owner
      edges: {pass: end, fail: end, needs_owner: owner}
```

| node | ai-core today (origin/main 7fdd3008) |
|------|--------------------------------------|
| claim | `bin/drain --card` (`bin/drain:1358`) runs the whole card; its claim part is `one_card()`: it checks the card's definition of done (`bin/drain:1043`), writes the fenced worker record (`:1132`) and starts the session (`launch()`, `:876`, called at `:1134`); the run dir comes from `bin/new-run` (`.claude/skills/task/references/pipeline.md:85`) |
| contract | `/task` step 4, `## done_condition` and `## check` (`.claude/skills/task/SKILL.md:24`) |
| implement | `/task` step 5, implement in the worktree with scoped tests (`.claude/skills/task/SKILL.md:30`) |
| review | Phase 5, the fresh `adversarial-review` (`.claude/skills/task/references/pipeline.md:150`) |
| evidence | `bin/evidence` runs the `## Verify` steps (`verify_steps()`, `bin/evidence:170`) and the check, red on HEAD and green on the tree (`:993`) |
| verdict | `bin/verdict-json` sets `overall` by arithmetic (`bin/verdict-json:268`); the review answer is one criterion (`:16`) |
| ship | `bin/drain` `ship_intent()` (`bin/drain:841`, called at `:1151`) runs `bin/ship-run` `ship()` (`bin/ship-run:1102`); it refuses a failing verdict (`:1111`), holds a merge it may not make (`merge_hold()`, `:955`), opens a squad run as a draft (`:55`) and merges only as `merge-policy.json` allows, after the pipeline succeeds (`:21`) |

Today ai-core has no CI fix loop: the forge merges when its pipeline passes, and a red pipeline waits for the owner.
The nearest setting is `maxRounds: 1` with no CI fix node.

## What stays out

- No implementation before the basic port exists: the Executor and AgentRunner ports and the Engine API in
  squad-core come first (the planned `docs/engine.md`).
- No node kinds beyond `deterministic` and `agent`. Parallel fan-out, sub-blueprints and loops other than retries and
  CI rounds wait for a real card that needs them.
- No merge permission in a blueprint.
