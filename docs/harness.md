# squad.harness/v1-draft: what squad gives a harness and what it must give back

A **harness** is the program that does one card's work: it reads the card, changes the repo, judges the change and,
when it may, opens a merge request. squad starts it, watches it and reads what it leaves behind. Any program that keeps
this contract can be a project's harness; a project that names none gets the built-in worker, `squad work`.

This is `squad.harness/v1-draft`. It is cheap to change until squad's first release, which renames it
`squad.harness/v1`; after that a change needs a new version. `squad harness check <project>` (below) proves a harness
keeps it.

## Plug a harness in

Name the command in the project's `squad.yaml`, then `squad apply app`:

```yaml
apiVersion: squad/v1
kind: Squad
metadata:
  name: app
spec:
  repos: [app]
  worker:
    command: [tools/my-harness, --root, "{root}", --card, "{card}", --name, "{key}"]
```

`spec.pipeline.worker` wins over `spec.worker.command` when both are set ([config](config.md#specpipeline-the-commands-squad-runs-for-a-card)).
With neither, or with `pipeline: builtin`, the worker is `{squad} work {project} {key}`, the built-in one.

## What squad gives the harness

### The command line

squad fills these in each argument of the command, as text:

| placeholder | becomes |
|---|---|
| `{root}` | the squad root: the absolute dir that holds `.claude/squad` |
| `{card}` | the card's absolute path, `<root>/.claude/squad/<project>/cards/<key>.md` |
| `{project}` | the project name, for example `app` |
| `{key}` | the card's key, the card file's name without `.md` |
| `{squad}` | the absolute path of the running `squad` binary |
| `{session}` | only in `spec.worker.resume`, added when squad resumes an interrupted worker (engine.md, Worker launch) |

The program runs from `{root}`; a relative program with a `/` (`tools/my-harness`) is the root's. It runs in its own
process group with stdin closed; stdout and stderr go to `<state>/<project>/logs/<key>.worker.log`.

### The environment

The harness inherits squad's environment, plus:

| variable | always | value |
|---|---|---|
| `SQUAD_PROJECT` | yes | the project |
| `SQUAD_DISPATCH` | yes | 12 hex digits naming this start; the fence key |
| `SQUAD_ATTEMPT` | yes | the attempt number, 1 for a card's first start |
| `SQUAD_LEASE_HOOK` | when `spec.pipeline.hooks.lease` is set | that command, `{project}` and `{key}` filled in |
| `SQUAD_MODEL`, `SQUAD_EFFORT`, `SQUAD_RUNNER` | when `<project>/model.json` sets them | the owner's pick |

`SQUAD_KEY` is not promised yet: the queue's start (`squad tick`) and the owner's rework round set it, but `squad run`
and the watch start a card without it. Take the key from `{key}`; `squad harness check` does not set it either.

### State paths

`<state>` is `<root>/.claude/squad`, `<runs>` is `spec.pipeline.runs` under the root (default `runs`).

| path | who writes it | what it is |
|---|---|---|
| `<state>/<project>/cards/<key>.md` | the owner or the lead | the card: YAML front matter (`title`, `repo`, ...) and a body |
| `<state>/<project>/workers/<key>.json` | squad, then the harness through the fence | the worker record |
| `<state>/<project>/leases/<key>.json` | the lease hook ([squad.lease/v1](schemas/lease.v1.md)) | the lease |
| `<state>/<project>/locks/<key>` | the harness, if it wants one | its own lock; squad's reaper removes it |
| `<state>/<project>/logs/<key>.*` | squad opens `<key>.worker.log` | the log |
| `<state>/<project>/cards/<key>.events.jsonl` | squad's commands, such as `squad end` | the card's events |
| `<runs>/<task_id>/` | the harness | its run folder, one per attempt |

When squad starts the harness, the record holds `key`, `repo`, `card`, `status: running`, `pid: null`, `reserved`,
`dispatch`, `attempt`, `retry_of`, `prior_status` and `prior_reason`; squad writes the child's `pid` unless the harness
wrote its own first.

### The lease

While the lease runs, squad leaves the harness alone. The lease hook (`squad lease {project} {key}` by default)
renews it; a harness wires it before and after each step it takes (for a coding agent, each tool call). With no step,
squad renews it while the harness still shows work (a live child process, a changing log), up to
`spec.lease.heartbeatMaxSeconds`. Once it runs out, squad stops the process group (SIGTERM), ends the attempt
`interrupted` and queues the card again. A harness that never writes a lease is not stopped by one: squad then
notices only that its process ended.

### The fence

Every write to the worker record is a compare-and-set: it holds only while the record still says `status: running`
with this start's `dispatch` and `attempt`. The simplest way is squad's own:

```sh
"$SQUAD" record app "$KEY" --dispatch "$SQUAD_DISPATCH" --attempt "$SQUAD_ATTEMPT" --json '{"status": "verified", ...}'
```

Exit 3 means squad moved on (it stopped this attempt or started another): the harness then writes, ships and unlocks
nothing more and exits 1. A record written past the fence is the one thing that corrupts the queue.

## What the harness gives back

### The run folder

`<runs>/<task_id>/`, where `task_id` is unique per attempt (the built-in worker uses `<key>-<dispatch>`):

| file | required | schema |
|---|---|---|
| `verdict.json` | yes, once the work was judged | [squad.verdict/v1](schemas/verdict.v1.md): `task_id`, `overall` (`met`, `met-with-unverified`, `unmet`), `criteria` |
| `SHIPPED.json` | when it opened a merge request | [squad.shipped/v1](schemas/shipped.v1.md): `task_id`, `branch`, `commit`, `mr_url`, `ts` |
| `STATE.md` | no | `## title`, `## risk` and the merge request sections `squad ship` reads; the optional outputs below |
| `screenshots/` | no | an optional output below |
| anything else | no | the harness's own; squad reads none of it |

### Optional outputs

`squad run-info` ([engine](engine.md#cli)) shows these when the harness leaves them and `null` when it does not; a
harness that leaves none still keeps the contract.

| output | where | what |
|---|---|---|
| worktree path | `STATE.md` `## worktree`, its first line without backticks (relative to `{root}`, or absolute); else the record's `agent_worktree` (absolute) | the git worktree that holds the change |
| why | `STATE.md` `## why` | a few plain sentences: the problem, what changed, what it means for the owner |
| how to check | `STATE.md` `## how_to_check` | the steps that verify the change and the result to expect |
| screenshots | the files under `<runs>/<task_id>/screenshots/`, up to 3 folders deep | pictures of the change |
| worker session id | the record's `session`; else its `agent_session` | the coding agent's session, to find its transcript |

The built-in worker writes `agent_worktree` and `agent_session` on the record; the others are free text a harness may
write; a `## ` line inside a fenced code block does not end a section. squad reads no other file of the run for them.

### The merge request

A harness that opened one writes `SHIPPED.json` and puts the same URL on the record as `mr_url`; squad follows it until
it merges or closes. One that opened none writes neither. A harness never merges: only `squad ship` does, under the
repo's `merge:` rules ([config](config.md#merge-rules-when-squad-ship-merges-by-itself)).

`squad ship` adds two fields to `SHIPPED.json` each time it runs, so the shipped record says what became of the merge:

| field | value |
|---|---|
| `merge_state` | `merged` when squad merged it; `held` when the request stays open for a person |
| `merge_why` | empty when merged; else one line naming the rule that held it, such as `CI red: build` or `risk medium is above merge.max_risk low` |

### The worker record at the end

Through the fence, once, at the end:

| field | value |
|---|---|
| `status` | one end from the table below |
| `reason` | one line a person can read |
| `task_id` | the run folder's name; empty only when no run was made |
| `mr_url` | the merge request, when there is one |
| `finished` | UTC time `YYYY-MM-DDTHH:MM:SSZ` |
| `pid` | `null` |

| end | when | what the queue does |
|---|---|---|
| `waits_owner` | a merge request is open (`mr_url`) | follows the request; the card is done when it merges |
| `done` | the request already merged | nothing more |
| `unmet` | the verdict is `unmet` | waits until someone queues the card again; no restart, no failure count |
| `verified` | the verdict passed and nothing shipped | as `unmet` |
| `failed` | the work broke before a verdict | counts toward `retries.restartMax` and `retries.maxFailures` |
| `queued` with `hold` and `until` | the harness hands the card back (a usage limit) | starts it again after `until` |

### Exit codes

| exit | means | the record |
|---|---|---|
| `0` | the harness wrote its end | any end above, never `running` |
| `1` | it could not write its end: a card it refuses, a refused fence, a broken disk | left as squad started it |
| `2` | bad arguments | left as squad started it |

squad does not read the exit code: it reads the record. A harness that exits with the record still `running` is
taken as dead, ended `failed` with `the worker process ended without writing its result` (or judged by its run's
verdict when it left one), and may be restarted. The codes exist so a person, a wrapper and `squad harness check` can
tell a clean end from a crash.

### What it must not do

Write outside its run folder and its card's own state files (record, lease, lock, log, events), the checkout at
`{root}` included: the change is made in a git worktree inside the run folder, as the built-in worker does; touch
another card's record; merge; push to the default branch.

## squad harness check

```
squad harness check <project> [--timeout <seconds>]
```

runs the project's harness once against a throwaway card and reports each contract point. It:

1. makes a throwaway root in the temp dir: a git repo with one commit and no remote (nothing can ship), project
   `app` with the project's worker command applied, and the card `harness-check` ("Add HELLO.md with one line"), with
   every field the drain's card rules ask for;
2. reserves the record as a start does (`status: running`, a fresh `dispatch`, `attempt: 1`);
3. starts the command with the start's placeholders and variables, `{root}` the throwaway root and `SQUAD_ROOT` set to
   it; no other `SQUAD_` variable of the caller passes through. A relative program with a `/` is the real project's, so
   `tools/my-harness` is found;
4. waits for it, at most `--timeout` seconds (default 3600; then it sends the process group SIGTERM and, 2 s later,
   SIGKILL); whatever is left of the group once the worker ended is killed too, before the files are compared;
5. prints one line per point, `PASS <point>: <why>` or `FAIL <point>: <why>`:

| point | passes when |
|---|---|
| `inputs` | the harness ended the record of the card, under the root and key it was given, keeping its `dispatch` and `attempt` |
| `verdict` | the record names a run whose `verdict.json` is squad.verdict/v1 with the same `task_id` |
| `mr` | the record's `mr_url` and the run's `SHIPPED.json` (squad.shipped/v1) agree, or neither names one and the status is not `waits_owner` or `done` |
| `exit` | exit 0 with the record ended, or 1 or 2 with the record left `running` |
| `scope` | no file in or beside the throwaway root changed, outside the run folder and the card's own state files, and the project's own `git status` shows no new entry outside its state dir |

It ends with `all 5 points pass` and exit 0, or `<n> of 5 points fail; kept <dir> for a look` and exit 1, keeping the
throwaway root. A project that does not exist exits 1; bad arguments exit 2 with the usage. The built-in worker runs
the real coding agent (`claude`) on the throwaway card, so a check costs one small agent run.

The throwaway project carries the project's worker command, `spec.pipeline.runs` and lease hook; no other pipeline
key. Run it while no other worker writes into the project's tree, or their files read as the harness's. Not checked:
the lease (a harness may finish before it matters), a refused fence (the check never moves on), a write to a file the
project's git ignores or that was already changed before the check, a write into the project's state dir, and writes
elsewhere on the machine.

## The two workers today

The built-in worker keeps v1. The default pipeline's worker (`bin/drain --root {root} --card {card} --name {key}`,
[integrations](integrations/)) predates it and differs:

| point | built-in `squad work` (v1) | `bin/drain --card` today | squad reads both? |
|---|---|---|---|
| exit codes | 0 for any end it wrote, 1 when it could not | 0 pass, 2 failed or fenced, 1 bad card, 75 usage-limit hold | yes: squad reads no exit code |
| end of a judged run | `unmet` or `verified` | `failed`, with the verdict in the run | yes: a `failed` record with a verdict reads as `unmet` or `verified` (engine.md, Run ends) |
| `overall` names | `met`, `met-with-unverified`, `unmet` | `all-met`, `all-met-with-unverified`, `unmet` | yes, for one release |
| `SQUAD_KEY` | not needed | sets it itself from `--name` | n/a |

squad's two start paths differ too: the queue's start sets `SQUAD_KEY` and `squad run`'s does not. v1 promises it
once both set it; until then the key comes from `{key}`.

No record format changes for v1. For `bin/drain` to keep v1 it needs to:

1. exit 0 whenever it wrote its end, including a failed run and a usage-limit hold, and 1 when the fence refused it;
2. write `unmet` or `verified` for a run with a verdict, instead of `failed`;
3. write the v1 `overall` names before the release that stops reading `all-met`;
4. pass `squad harness check` on its project; the check names anything else it breaks.
