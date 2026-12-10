# Integration: ai-core

ai-core is the Claude Code control plane squad grew up in. squad started as ai-core's Python `bin/squad`; this repo
is its Rust rewrite. ai-core is no longer needed to run squad: a repo with only a `squad.yaml` and its cards runs on
the built-in pipeline (`pipeline: builtin`, see [config.md](../config.md)). This file is the one place in the docs
that names ai-core, so a reader who does not use it can skip it.

## Current state (2026-12-10)

ai-core stays on its own worker, `bin/drain`, and keeps its own merge rules, `bin/ship-run` with `merge-policy.json`.
It is not moving to `squad work`: the built-in worker opens its own pull request and never hands shipping back to a
harness ship command. `squad ship` and the `merge:` block in [config.md](../config.md) are for other projects.

## The default pipeline is ai-core's

A `squad.yaml` with no `pipeline` key runs the default pipeline: the commands in the `spec.pipeline` block of
[config.md](../config.md#specpipeline-the-commands-squad-runs-for-a-card) (`bin/new-run`, `bin/drain`, `bin/evidence`,
`bin/verdict-json`, `bin/ship-run`, `bin/corrections adapter`). Those are ai-core's tools, so ai-core's own
`squad.yaml` needs no `pipeline` key. Everywhere else the docs call it "the default pipeline".

- The run folder is ai-core's `runs/<task_id>/`, with `verdict.json`, `SHIPPED.json` and `STATE.md`.
- `bin/verdict-json` still writes `all-met` and `all-met-with-unverified`; squad reads them as `met` and
  `met-with-unverified` for one release ([verdict.v1.md](../schemas/verdict.v1.md)). The test fixtures of that shape
  are `crates/squad-core/tests/fixtures/legacy/`.
- `bin/ship-run` writes `SHIPPED.json` in the [shipped.v1](../schemas/shipped.v1.md) shape with more fields.
- The lease hook output is Claude Code's `PreToolUse` shape, which ai-core's hooks read.

## ai-core's scheduled jobs

`squad setup` offers the jobs a project lists in its `.claude/squad/jobs.yaml`, else the built-in list (one job,
`squad-revive`). Until this card the built-in list was ai-core's. ai-core keeps its jobs by committing this file as
`.claude/squad/jobs.yaml` in its checkout:

```yaml
apiVersion: squad/v1
kind: Jobs
metadata:
  name: ai-core
spec:
  pick: [auto-push, nightly-suites, drain, wiki-ingest, morning-digest, squad-revive]
  schedules:
  - name: auto-push
    every: 10m
    command: [bin/auto-push]
    log: queue/log/auto-push.log
  - name: nightly-suites
    at: "01:30"
    command: [bin/nightly-suites]
    log: queue/log/nightly-suites.log
  - name: drain
    at: "02:30"
    command: [bin/drain]
    log: queue/log/drain.log
  - name: wiki-ingest
    at: "03:30"
    command: [bin/wiki-autoingest]
    log: queue/log/wiki-ingest.log
  - name: wt-prune
    at: "04:30"
    command: [bin/wt-prune, --apply]
    log: queue/log/wt-prune.log
  - name: morning-digest
    at: "08:30"
    command: [bin/morning-digest]
    log: queue/log/morning-digest.log
  - name: squad-revive
    at: login
    command: [squad, revive]
    log: queue/log/squad-revive.log
```

The tests use the same list, under the neutral project name `acme`: `crates/squad-cli/tests/fixtures/setup/jobs.yaml`.

## Task sources: what ai-core's intake writes

`squad intake <p>` reads a project's `github-issues` and `jira` sources itself (engine.md, `squad intake`), so a
machine with no ai-core gets the same files, draft file names included, so either intake's dedup sees the other's
drafts; ai-core's `bin/intake --project <p>` stays the scheduled caller until ai-core switches to the squad command. ai-core's `bin/intake --project <p>` is the intake of
[engine.md](../engine.md) (Task sources and tracker drafts). It
reads the project's sources from `squad show <p> --json`, and after each pass writes `.claude/squad/<p>/sources.json`
and one `.claude/squad/<p>/drafts/<source>-<source_id>.json` per ticket in the shapes engine.md gives. It keeps a
draft file after `squad decide` set it `approved` or `rejected`, and its dedup by (source, source_id) reads those
files, so a rejected ticket never comes back. Under `into: owner` the draft waits in `squad queue` for the owner's
approve (Agent Cockpit's Take, Reject and Later buttons run `approve`, `reject` and `defer`); under `into: lead` intake
writes the lead's `inbox/` itself. Agent Cockpit's sources strip reads `squad sources <p> --json`, which carries secret
names and whether they resolve, never a value.

## Recorded fixtures

`tests/contract/`, `tests/board/` and `tests/py/` were recorded byte for byte from ai-core's Python squad, in an
ai-core checkout. The `tests/contract/*.json` cases keep the paths and project names they were recorded with
(`ai-core`): they are never edited in squad, and a red fixture is a bug in the Rust code. In `tests/board/` and
`tests/py/` the state-root folder `ai-core` was renamed to `acme` in every file of a case at once, the same rename in
its input, command and expected output; the replay stays byte for byte. The open-source check
(`crates/squad-cli/tests/open_source.rs`) counts every mention of ai-core outside `tests/contract/*.json` and this file,
and fails on one.

## Where the event log came from

Citations `ai-core:<file>:<line>` point at ai-core's `origin/main` (commit `75a23f03`, 2026-12-03). Line numbers
drift; the function name next to each one is the stable anchor. The plan that builds on them:
[observability.md](../observability.md).

| What | Where | What it does |
|------|-------|--------------|
| Thread journal | ai-core:bin/squad:2284-2288 `journal()` | One file per card, `.claude/squad/<p>/cards/<key>.events.jsonl`; a thread with no card gets `threads/<id>.events.jsonl`. |
| Event writer | ai-core:bin/squad:2320-2334 `emit()` | Appends one JSON line under an `flock` of the journal. Fields: `n` (line number), `ts`, `thread`, `actor`, `type`, `text`, plus free keyword fields. Empty fields are left out. |
| Status as events | ai-core:bin/squad:3187 `sync()` | Writes `state`, `step`, `mr`, `proof`, `summary` once per change of the worker record. It runs only for a card with a thread. |
| Start lines | ai-core:bin/squad:1502 | `run` event with the `started`, `waiting` or `refused` line of `start_cards()`. |
| Lease loss | ai-core:bin/squad:3143-3165 `leases_due()` | Heartbeat renewal at :3156 writes the lease file only, no event. A lost lease writes `lease_lost` and `outcome` (`release`) at :3162-3163. |
| Quiet ask | ai-core:bin/squad:1757 | `message` from `watcher` to `worker-<key>`. |
| Outcome read | ai-core:bin/squad:3178-3184 `outcome()` | The last `outcome` event since the worker started, else a value derived from the worker status. |
| Owner decisions | ai-core:bin/squad:169, :752-754 `decide()` | One global file `.claude/squad/decisions.jsonl`: `ts, id, verb, feedback, kind, project, status, message, actor`. Also written at :1725 (merged in the forge) and :2723 (card rework). |
| Decision in thread | ai-core:bin/squad:757 | The same decision copied as a `decision` event into the card's thread. |
| Fence | ai-core:bin/squad_fence.py `TRANSITIONS` | Compare-and-set on the worker record. It writes no event. |
| Hold | ai-core:bin/squad:1623-1624 | `hold: limit` and other holds are fields on the worker record. No event of their own. |
| Cost | ai-core:bin/drain:816-822 `cost()`, set at :1136 | After the worker exits: `{minutes, turns, tool_calls, tokens_weighted}` in the worker record. Tokens come from `bin/token-cost`. |
| Token weights | ai-core:bin/token-cost (docstring) | Weighted tokens: input 1, 5m cache write 1.25, 1h cache write 2, cache read 0.1, output 5. Read from the session transcripts. |
| Metrics rows | ai-core:metrics/README.md:63-71 | `tokens_weighted`, `tokens_run`, `duration_min`, `agent_min` per task in `metrics/tasks.jsonl`. |
| Benchmark cap | ai-core:bin/replay:1034-1041 `over()`, flag at :1241 | `--budget-wtok N`: once the queue's rows spent N weighted tokens, no new run starts; started runs finish. No default value; the caller passes N (40M and 400M in ai-core's reports). |
| Daily cap | ai-core:reports/2026-12-03-squad-worker-limit.md:36 | None. The provider's usage limit is the only stop. |

Gaps: the fence itself writes no event; only a later `sync()` pass records a new status, once per change and only for a
card. A hold writes no event of its own; for a card, the `run` start line carries its reason text (ai-core:bin/squad:1502).
A config change writes no event. A verdict appears only as `data.verdict` inside the `summary` event
(ai-core:bin/squad:3208-3210, read by `run_summary()`). Cost lives only in the worker record and the metrics row;
tokens are one weighted sum, not in, out and cache; nothing stops a run for spend.

## Where each blueprint node lives in ai-core

The nodes of the default blueprint ([blueprint.md](../blueprint.md#default-blueprint)) in ai-core's code. The earlier
plan was ai-core's `docs/squad-plan.md` at commit `7fdd3008`.

| node | ai-core today (origin/main 7fdd3008) |
|------|--------------------------------------|
| claim | `bin/drain --card` (`bin/drain:1358`) runs the whole card; its claim part is `one_card()`: it checks the card's definition of done (`bin/drain:1043`), writes the fenced worker record (`:1132`) and starts the session (`launch()`, `:876`, called at `:1134`); the run dir comes from `bin/new-run` (`.claude/skills/task/references/pipeline.md:85`) |
| contract | `/task` step 4, `## done_condition` and `## check` (`.claude/skills/task/SKILL.md:24`) |
| implement | `/task` step 5, implement in the worktree with scoped tests (`.claude/skills/task/SKILL.md:30`) |
| review | Phase 5, the fresh `adversarial-review` (`.claude/skills/task/references/pipeline.md:150`) |
| evidence | `bin/evidence` runs the `## Verify` steps (`verify_steps()`, `bin/evidence:170`) and the check, red on HEAD and green on the tree (`:993`) |
| verdict | `bin/verdict-json` sets `overall` by arithmetic (`bin/verdict-json:268`); the review answer is one criterion (`:16`) |
| ship | `bin/drain` `ship_intent()` (`bin/drain:841`, called at `:1151`) runs `bin/ship-run` `ship()` (`bin/ship-run:1102`); it refuses a failing verdict (`:1111`), holds a merge it may not make (`merge_hold()`, `:955`), opens a squad run as a draft (`:55`) and merges only as `merge-policy.json` allows, after the pipeline succeeds (`:21`) |
