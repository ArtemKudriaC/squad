# Observability: event log, cost and budget (plan)

Status: plan only. No code in this repo writes these events or enforces these budgets yet. The card
`squad-rs-core-adapter-traits` builds the `Event` type in squad-core from this document.

Citations `ai-core:<file>:<line>` point at ai-core's `origin/main` (commit `75a23f03`, 2026-12-03). Line numbers
drift; the function name next to each one is the stable anchor.

## 0. Today in ai-core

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

## 1. Event schema

One JSON object per line, one line per transition or decision. Append only: a writer never edits or deletes a line.

| Field | Type | Meaning |
|-------|------|---------|
| `n` | int | 1 + the count of non-blank lines already in its file, taken under the file lock, as ai-core's `emit()` counts. Kept from today: reactions and `reads.json` point at it. |
| `ts` | string | UTC, `YYYY-MM-DDTHH:MM:SSZ`, as today. |
| `project` | string | The namespace (`<p>`). |
| `work_item_id` | string or null | The card key or thread id. Null on a project-level event. |
| `run_id` | string or null | The run's task id (`runs/<task_id>`), once a run exists. |
| `attempt` | int or null | The worker record's attempt number. |
| `actor` | string | Who caused the change: `owner`, `lead-<p>`, `worker-<key>`, `watcher`, `squad` (the engine), or an adapter name when the adapter itself caused it (a forge merge seen by `git-forge`). |
| `adapter` | string or null | Which adapter carried out or reported the change (`claude-code`, `git-forge`). Null when core alone did it. When `actor` is an adapter name, `adapter` holds the same name. |
| `type` | string | One of § 2. |
| `from`, `to` | string or null | Old and new value for a move (fence status, hold, lease). |
| `reason` | string or null | Human words: why. Today's `text` goes here. |
| `data` | object | Type-specific fields (§ 3 for usage). Unknown keys are kept by every reader. |

Files:

- Per work item: `<state>/<p>/cards/<key>.events.jsonl`, the same path as today. Threads keep `threads/<id>.events.jsonl`.
- Per project: `<state>/<p>/events.jsonl` for events with no work item: `config.applied`, `budget.reached`, and
  `owner.decision` on a queue item that resolves to no card.
- Every event is written once, to one file: its work item's file when `work_item_id` is set, else the project log.
  `squad audit <p> <item>` reads the item's file; `squad audit <p>` reads the project log. No event appears twice.

Writing: one writer function in squad-core (the `Store` port) holds the file lock, sets `n` and `ts`, and appends.
Squad-core names no adapter: the `adapter` field is a string the adapter passes in.

Old lines, no rewrite. Until cutover the Rust binary writes today's shape (byte compatibility). Cutover is the one
release that retires ai-core's Python squad (the cutover step of ai-core's `reports/2026-12-03-squad-repo-plan.md`);
the new writer ships in that release and in no earlier one, so the switch is the version, not a runtime flag. From
cutover new lines use this schema and go after the old lines in the same file; `n` keeps counting across both. A
reader tells them apart by the `project` field: an old line has none. Folding of a continuing card's journal
(ai-core's `fold()`) keeps working the same way: folded lines are renumbered and carry `folded_from`. It maps an old
line at read time:

| Old line | New field |
|----------|-----------|
| `n`, `ts`, `actor`, `type` | same names; old types (`state`, `lease_lost`, `outcome`, `run`, ...) stay as written, and a reader treats an old `state` as a `fence.move` |
| `thread` | `work_item_id` |
| file path `<p>/...` | `project` |
| `text` | `reason` |
| `state` event `status` | `to` (and `from` from the previous `state` line) |
| every other key (for example `step`, `mr`, `risk`, `outcome`, `id`, `verb`, `feedback`, `status` outside `state`, `schema`, `data`, `mentions`, `target`, `emoji`, `folded_from`) | `data.<key>` |
| none | `run_id`, `attempt`, `adapter`: null |

`decisions.jsonl` rows map at read time to `owner.decision` in the project log of their `project` field: `ts` same,
`work_item_id` null, `id` to `data.queue_id` (a queue item id such as `<repo>:mr-<n>`, not a card key), `verb` to
`to`, `message` to `reason`, `feedback`, `kind`, `status` to `data`, `actor` same (null when the row has none: the
forge-merge rows written at :1725 carry no `actor`). The `decision` copies ai-core wrote into card threads (:757) stay in the card files, so `squad audit <p>
<item>` shows each old decision once and `squad audit <p>` shows the global rows once. After cutover `decide` writes
one `owner.decision`: to the card's file when the queue item resolves to a card (`work_item_id` = its key,
`data.queue_id` = the item id), else to the project log. The global `decisions.jsonl` is read, never written again.

## 2. Which transitions write an event

One change writes exactly one event, at the moment the state changes, by the code that changes it. A status change is
always one `fence.move`, written by the fence after a successful compare-and-set; its `reason` code names why. So a
stop or a lease loss is one `fence.move`, not two events.

| Transition | `type` | `from` / `to` | `reason` code / written by |
|------------|--------|---------------|------------|
| Any status change of `TRANSITIONS` | `fence.move` | old / new status | the fence; `reason` one of the codes below, or `step` for normal progress |
| Start | `fence.move` | `queued` / `running` | `start`; `data.session` from the AgentRunner |
| Stop | `fence.move` | `running` / `stopped`, `stalled`, `cancelled` | `owner`, `stalled`, `budget`, `closed` |
| Lease loss | `fence.move` | `running` / `interrupted` | `lease`; the requeue that follows is a second change and a second `fence.move` |
| Hold set or cleared (`limit`, `slots`, `drift`, `after`, `budget`) | `hold` | old / new hold | `start_cards` and the watcher. A start refused for budget is a hold `budget`, the only event of that refusal. |
| Run end with usage | `run.end` | none | the engine, when the AgentRunner returns; `data.usage` (§ 3) |
| Usage during a run | `run.usage` | none | the engine, when the AgentRunner reports usage mid-run (optional) |
| Lease renewal refused (hard stop) | `lease.refused` | none | the watcher, § 4 |
| Quiet ask | `ask.quiet` | none | the watcher; `data.to` is `worker-<key>` |
| Verdict | `verdict` | none | the Verifier adapter; `to` is `all-met`, `unmet`, ...; `data.path` the verdict file |
| Ship | `ship` | none | the Forge adapter; `data.url` the merge request |
| Owner decision | `owner.decision` | none / verb | `decide`, and the forge merge seen by the watcher |
| Config apply | `config.applied` | old / new snapshot digest | `squad apply`; `data.diff` as `squad plan` prints it |
| Budget crossed | `budget.reached` | none | the watcher, once per window and limit (marker in § 4's spend file) |
| Board events (`message`, `reaction`, `resolve`, `reopen`, `command`) | same names | none | unchanged |

The heartbeat renewal stays silent: it fires every few minutes and changes no state a reader needs.

## 3. Run and cost fields

`run.end` (and any `run.usage` the runner reports during a run) carries `data.usage`:

| Field | Meaning |
|-------|---------|
| `tokens_in` | Input tokens, not cached |
| `tokens_out` | Output tokens |
| `cache_read` | Cache-read tokens |
| `cache_write` | Cache-write tokens (`data.usage.cache_write_ttl` splits them when the runner reports the split) |
| `tokens_weighted` | Computed from the four counts with today's weights (ai-core:bin/token-cost) when the counts are present, else the runner's own weighted figure |
| `cost` | Money, with `cost_currency`, only when the runner reports it |
| `wall_min` | Wall-clock minutes of the run |
| `turns`, `tool_calls` | As today's `cost()` |

Rule: the values are what the AgentRunner reports. No field is estimated. A field the runner does not report is
null, never a guess. `tokens_weighted` is arithmetic on reported counts, so it is not an estimate.

Today's source is narrower than this table. ai-core's `cost()` returns only `minutes`, `turns`, `tool_calls` and
`tokens_weighted`; `bin/token-cost` reads the per-message usage from the transcripts but prints only the weighted sum.
The claude-code AgentRunner therefore starts at parity: `tokens_weighted`, `wall_min`, `turns`, `tool_calls` filled,
the four counts and `cost` null. The transcript reader already reads the per-kind fields of each message
(ai-core:bin/token-cost `weigh()`) but adds up only the weighted figure; summing each kind is new code in the code
card, not this plan's work. `run.usage` mid-run is optional for an adapter; an
adapter that sends it lets the watcher see spend before the run ends.

Every `data.usage` is cumulative for its run and attempt: the totals so far, never a delta.

## 4. Budget fields on the Squad resource

```yaml
kind: Squad
spec:
  budget:
    run: { tokens_weighted: 30000000, wall_min: 240 }   # one run
    day: { tokens_weighted: 200000000 }                 # one project, one UTC day: no new start past it
    hard: { tokens_weighted: 400000000 }                # one project, one UTC day: everything stops
```

All fields are optional; an absent field is no limit. The values above are examples, not defaults. `day` works as
ai-core's `--budget-wtok` works today: running runs finish. `hard` is the stop that ends them too.

How spend is counted:

- Unit: `tokens_weighted` from `data.usage` (§ 3).
- A run's spend is the latest cumulative `data.usage` of each (`run_id`, `attempt`), summed over its attempts. A retry
  never drops the earlier attempt's spend.
- A project's spend for a UTC day: each `run.usage` or `run.end` adds its increase over the previous report of the
  same (`run_id`, `attempt`), counted on the day of the later event. A run that spans midnight splits across the two
  days.
- The engine keeps these sums in `<state>/<p>/spend.json`, updated under its lock in the same call that appends a
  usage event, together with the `budget.reached` markers already written. It is a cache: lost or stale, the engine
  rebuilds it from the log. The watcher reads this file, not every journal, on each pass.

Enforcement points:

| Point | Check | Action |
|-------|-------|--------|
| Before a start | project spend today >= `day` or >= `hard` | refuse: `hold` to `budget`; the card stays queued |
| Each watcher pass | a run's spend >= `run.tokens_weighted` or its minutes >= `run.wall_min` | stop it: `fence.move` to `stopped`, reason `budget` |
| Each watcher pass | project spend today >= `hard` | stop every running run: `fence.move` to `stopped`, reason `budget` |
| Lease renewal | project spend today >= `hard` | no renewal: `lease.refused`; the lease runs out |
| First crossing of any limit | | one `budget.reached` with the limit and the spend |

A run with no usage reported yet counts as 0. The watcher does not guess it.

## 5. Queries

Two Engine calls; the `squad` CLI prints them and the squad-d daemon serves the same calls (docs/engine.md, planned):

- `squad runs <p> [--since <date|Nd>] [--json]`: one row per run: `run_id`, `work_item_id`, `attempt`, `adapter`,
  started, ended, outcome, `wall_min`, the usage fields, and the run's budget stop if any. Built from `fence.move`
  (start, stop) and `run.*` events. Text is a table; `--json` is one object per line.
- `squad audit <p> [<work item>] [--json]`: every event of the work item's file, or of the project log, in `n` order,
  old lines mapped as § 1 says.

Both read the log only, never the worker records.

## 6. Secrets

An event never holds a secret value. A secret appears only as a reference, `env:NAME` or `keychain:NAME`, as in the
config. ai-core's bin/drain filters secret-named variables out of a worker's environment (ai-core:bin/drain:803-805),
with named exceptions: a keep list, `GIT_CONFIG_KEY_*`, and the worker's own `CLAUDE_CODE_OAUTH_TOKEN` added back at
:812. Values in the environment are therefore never copied into an event; only the variable name may appear.
The code card adds a test: a run with a fake secret in its environment leaves no copy of the value in any log file.

## 7. Later, not now

Scorers and benchmarks will read this log: `run.end` usage per `run_id` and `attempt`, `verdict`, `ship`. Readers
keep unknown types and unknown `data` keys, so a later `score.*` type needs no schema change. ai-core's
`metrics/replays.jsonl` stays the benchmark record until then.
