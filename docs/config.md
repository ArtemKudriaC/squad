# Config: squad.yaml and machine.yaml

Two files set every limit the engine uses. Both are Kubernetes-style resources: `apiVersion: squad/v1`, a `kind`,
`metadata.name` and a `spec`.

| file | kind | where | one per |
|---|---|---|---|
| `squad.yaml` | `Squad` | `<state>/<project>/squad.yaml` (ai-core: `.claude/squad/ai-core/squad.yaml`) | project |
| `machine.yaml` | `Machine` | `$SQUAD_MACHINE`, else `~/.config/squad/machine.yaml` | machine |

A missing file gives the defaults below, except a machine file named by `$SQUAD_MACHINE`: that one must exist. Every yaml block in this document is a test fixture
(`crates/squad-core/tests/layout.rs` parses each one), so an example here always parses.

## squad.yaml

```yaml
apiVersion: squad/v1
kind: Squad
metadata:
  name: ai-core
spec:
  lead: claude-lead                 # who runs the project's lead session; default none
  workers:
    max: 3                          # 1 to 10; default 3
  merge:                            # who merges a passing run, by the risk it rated
    low: auto                       # auto, lead or owner; default auto
    medium: lead                    # default owner
    high: owner                     # default owner
  test:
    command: [bin/test-all, --pr, origin/main]   # default none
  cardsDir: cards                   # default cards
  repos: [ai-core]                  # default []
  worker:
    command: [bin/drain, --root, "{root}", --card, "{card}", --name, "{key}"]   # default none: no card starts
    resume: [--resume, "{session}"]                                          # default
  rust: false                       # true when this project runs on the Rust squad; default false
  secrets:
    GITLAB_TOKEN: env:GITLAB_TOKEN  # a reference only: env:NAME or keychain:NAME
```

The minimal file of the first squad merge request still parses, with every other value at its default:

```yaml
apiVersion: squad/v1
kind: Squad
spec:
  workers:
    max: 2
  cardsDir: cards
  repos: [ai-core]
```

## spec.pipeline: the commands squad runs for a card

`spec.pipeline` in squad.yaml names the commands squad runs for a card and the run folder it reads back. With no
`pipeline` key, every value is the one ai-core uses today, below, so ai-core's squad.yaml needs no change. A key left
out of the block keeps its default. This block is a test fixture too (`crates/squad-core/tests/pipeline_contract.rs`):

```yaml pipeline
apiVersion: squad/v1
kind: Squad
spec:
  pipeline:
    runs: runs                                          # run folders: <runs>/<task_id>/, from the project root
    new_run: [bin/new-run, "{repo}"]                    # makes a run and prints its task_id
    worker: [bin/drain, --root, "{root}", --card, "{card}", --name, "{key}"]   # starts the worker
    evidence: [bin/evidence, "{repo}", "{task_id}"]     # runs the repo's checks for the run
    verdict: [bin/verdict-json, "{task_id}"]            # writes <runs>/<task_id>/verdict.json
    ship: [bin/ship-run, "{repo}", "{task_id}"]         # writes <runs>/<task_id>/SHIPPED.json
    forge: [bin/corrections, adapter]                   # answers merge request state over squad.adapter/v1
    hooks:
      lease: [squad, lease, "{project}", "{key}"]       # the worker's lease, before and after each tool call
      stop: []                                          # runs when the worker ends; default none
```

- `pipeline.worker` with no value takes `spec.worker.command` when that is set, so a project that sets only
  `spec.worker.command` keeps it.
- `runs` is one value; every other key is a command list, `[a, b]` or one item per line.
- An unknown key under `spec.pipeline` or `spec.pipeline.hooks` is an error with its line, for example
  `squad.yaml:6: unknown key spec.pipeline.shipp`; `squad config` exits 1 with it.
- `squad config` lists the `pipeline.*` values only when the project has a `pipeline` key, so its output for a project
  with no block is the same as before.

The files the pipeline writes and the requests squad sends have versioned schemas:
[verdict](schemas/verdict.v1.md), [shipped](schemas/shipped.v1.md), [lease](schemas/lease.v1.md) and
[adapter](schemas/adapter.v1.md). In this release the block is a contract only: squad still starts
`spec.worker.command`, reads `runs/` and asks the forge that `SQUAD_FORGE_COMMAND` names. The card
squad-rs-pipeline-runner makes squad read each of them through `spec.pipeline`.

## machine.yaml

```yaml
apiVersion: squad/v1
kind: Machine
metadata:
  name: mac
spec:
  workers:
    max: 6                          # 1 to 20, workers over all projects; default 6
  load:
    max: 8                          # start no worker while the 1-minute load is at or above it; default 2 x CPUs
  schedules:
  - name: drain
    every: 10m                      # a count, then s, m, h or d
    command: [bin/drain]
    project: ai-core                # run in this project's path; default $HOME
    log: queue/log/drain.log        # stdout and stderr, read from the project's path; default below
  - name: morning-digest
    at: "07:30"                     # HH:MM local time, or login or boot: when the service manager starts
    command: bin/morning-digest     # a string is split on spaces
  projects:
  - name: ai-core
    path: ~/IdeaProjects/ai-core    # ~/ is $HOME; a relative path is read from this file's directory
  secrets:
    SLACK_TOKEN: keychain:squad-slack
  path: /opt/homebrew/bin:/usr/bin:/bin   # the PATH every unit gets; default: the PATH of the shell
```

`spec.schedules` and `spec.projects` are checked here; `squad setup` writes them and `squad apply` installs the
schedules (below). A schedule's `project` must be one of `spec.projects`. With no `log`, a Mac unit logs to
`~/Library/Logs/squad/<name>.log` and a Linux unit to the journal.

## squad setup, plan and apply

Each machine gets its jobs the same way: `squad setup` writes machine.yaml, `squad plan` shows what is not yet
installed, and `squad apply` installs it.

`squad setup [--answers <file>]` asks four questions on stderr and offers the current machine.yaml as each default.
An empty answer takes the default; a bad answer is asked again.

| key | answer | first-run default |
|---|---|---|
| `name` | the machine's name, a-z, 0-9 and - | `hostname -s` |
| `projects` | `name=path` words; the path must exist | the checkout around the current directory (the nearest one with `.git` or `.claude/squad`), else the built-in list's `checkout` when it exists, else `none` |
| `jobs` | job names from the chosen projects' job lists, or `none` | the lists' `pick` |
| `apply` | `yes` runs `squad apply` at the end | `no` |

Each project lists the jobs it offers in `<project>/.claude/squad/jobs.yaml`, a `Jobs` resource. Its
`spec.schedules` take the keys of a machine.yaml schedule except `project`: a job runs in its project. `spec.pick`
names the jobs a first run picks. Two chosen projects may not list the same job name. A bad jobs.yaml stops setup
with its file, line and reason. When no chosen project has a jobs.yaml, setup offers the built-in list,
`crates/squad-adapters/default-jobs.yaml`, and its jobs run in the first chosen project. The built-in list is ai-core's
(its `docs/squad-jobs.md`); its `metadata.name` and `spec.checkout` give the first-run project. A project's
jobs.yaml has the same form as that file, without `metadata` and `checkout`.

Setup keeps a chosen job's entry as machine.yaml has it, so an edit stays: `command: [env, DRAIN_SKIP_REPOS=agent-cockpit,
bin/drain]` on the agent-box, or `[timeout, 90m, bin/nightly-suites]` for a time limit. It keeps every schedule that is
not a listed job and `spec.path`, removes the listed jobs not chosen, each with a line on stderr (`squad setup: removed schedule drain: it is not in the jobs answer`), and adds the new ones. Setup never removes a
project that a schedule runs in, unless that schedule is a listed job the answer keeps: then setup moves it to the
job's project, and drops it with a line on stderr when its command is not there
(`squad setup: dropped schedule auto-push: it moves to project new, and /h/new/bin/auto-push does not exist there`).
Setup refuses a newly picked job whose relative command does not exist in its project, when that project is a git
checkout: `squad: jobs: job drain runs bin/drain in project squad, and /h/squad/bin/drain does not exist`. In a
project folder that is not a git checkout, interactive setup keeps the job and prints one warning line on stderr
(`squad setup: warning: job drain runs bin/drain in project plain, and /h/plain/bin/drain does not exist; /h/plain is
not a git checkout`); an answers file stays silent. Any other
schedule keeps its project, and an answer that drops that project is refused with
`squad: projects: schedule backup runs in project blog; keep that project or remove the schedule from machine.yaml`.
On a terminal setup asks again; with `--answers` it exits 1 and leaves machine.yaml as it was. Setup writes the file
only when its text changes, so a second run with the same answers changes nothing. Comments are not kept.

`--answers <file>` reads the same keys from a file, one `key: value` per line, for a machine with nobody at the
keyboard (the agent-box, a Hetzner server). A key left out takes its default; an unknown key or a bad answer stops
setup with exit 1 and writes nothing.

```text
name: agent-box
projects: ai-core=~/work/ai-core
jobs: drain nightly-suites auto-push squad-revive
apply: yes
```

`squad plan` prints one line per unit and exits 0 for `no change`, 2 for changes, 1 for a bad machine.yaml:

```text
+ drain at 02:30
~ nightly-suites at 01:30 -> at 01:45
- wt-prune at 04:30
! morning-digest at 08:30: installed outside squad; apply --force replaces it
```

`+` adds a unit, `~` changes one, `-` removes one squad installed. `!` marks a unit file squad did not write, or one
edited since squad wrote it: `squad apply` leaves it and exits 1; `squad apply --force` replaces or removes it.
`squad apply` prints the lines it carried out and records each unit and its files in `~/.config/squad/installed.json`;
a unit whose load fails is not recorded, so the next plan shows it again. Apply after apply prints `no change`.

| | Mac (launchd) | Linux (systemd user units) |
|---|---|---|
| files | `~/Library/LaunchAgents/local.<project>.<name>.plist` | `~/.config/systemd/user/<project>-<name>.service`, and `.timer` for a time |
| every | `StartInterval` and `RunAtLoad` | `OnActiveSec=0`, `OnUnitActiveSec` |
| at HH:MM | `StartCalendarInterval` | `OnCalendar`, `Persistent=true` |
| at login or boot | `RunAtLoad` | a service `WantedBy=default.target`, `RemainAfterExit=yes` |
| load | `launchctl bootout` then `bootstrap gui/<uid>`, tried up to three times a second apart | `systemctl --user daemon-reload`, `enable`, `restart` |
| remove | `launchctl bootout` | `systemctl --user disable --now`, then `daemon-reload` |

A schedule with no project gets the prefix `squad`. A unit gets `spec.path`, else the PATH of the shell that ran apply; a command
that starts with a relative path such as `bin/drain` is read from the project's path, and a bare program such as `env` is looked up in that PATH. The names match
ai-core's `bin/drain-schedule` labels and the agent-box timers, so the units those installed show as `!`, and
`squad apply --force` takes them over.

`SQUAD_SERVICE_MANAGER` (`launchd` or `systemd`) overrides the OS's manager. `SQUAD_SERVICE_COMMAND` names the program
run instead of `launchctl` or `systemctl`, with the same arguments: the tests set it to a fake. With a `HOME` inside the
temp directory and no `SQUAD_SERVICE_COMMAND`, apply refuses to run, so a test never loads a real unit.

## squad doctor

`squad doctor [--json]` checks this machine and changes nothing: it reads files and asks the service manager only
(`launchctl print`, `systemctl --user show`). It prints one line per row and exits 1 when any row fails, else 0.

- machine.yaml: a missing file fails with the fix `squad setup`; an invalid one fails with its file and line, and no job
  is checked.
- Each project's `<path>/.claude/squad/<name>/squad.yaml`, when it exists: an invalid one fails with its file and line.
- Each schedule in machine.yaml: one `ok` line, or one line per failure, each with its fix:

| failure | fix |
|---|---|
| a unit file is missing: `not installed` | `squad apply` |
| a unit file is not what machine.yaml gives: `the installed unit differs from machine.yaml` | `squad plan`, then `squad apply` |
| `not loaded` (systemd: not enabled, or its timer not active) | `launchctl bootstrap gui/<uid> <plist>` or `systemctl --user enable --now <unit>` |
| `last run <time>, over 2x its interval <every>`; an `at HH:MM` job has the interval 1d; a login or boot job is never late | see the log |
| `last exit <n>`, n not 0 | see the log |

The last run is systemd's `ExecMainStartTimestamp`; launchd keeps no run time, so it is the log file's change time.
With no run yet, the time is the unit file's: `no run since install at <time>`.

```
ok auto-push every 10m: last run 2026-12-04T09:20:00Z
FAIL nightly-suites at 01:30: not loaded; run `launchctl bootstrap gui/501 ~/Library/LaunchAgents/local.ai-core.nightly-suites.plist`
FAIL squad-revive at login: last exit 1; see ~/IdeaProjects/ai-core/queue/log/squad-revive.log
```

`--json` prints the same rows as a list of `{"name", "when", "status": "ok" | "fail", "what", "fix"}`; `fix` is
`null` on an ok row. A config row has an empty `when` and its `file:line` as the name.

## Validation

`squad config` and `squad tick` read both files and stop on the first error, with exit 1 and one line on stderr:
`<file>:<line>: <reason>`. For example:

| mistake | line |
|---|---|
| an unknown key | `squad.yaml:7: unknown key spec.wrkers` |
| a wrong type | `squad.yaml:6: spec.workers must be a mapping` |
| a zero or negative cap | `machine.yaml:7: spec.workers.max is -1, not a whole number from 1 to 20` |
| a load limit of 0 or below | `machine.yaml:7: spec.load.max is 0, not a number above 0` |
| a secret given as a value | `squad.yaml:7: spec.secrets.TOKEN is a value; give a reference: env:NAME or keychain:NAME` |
| a token anywhere | `squad.yaml:7: spec.worker.command holds a secret as a value; give a reference: env:NAME or keychain:NAME` |
| a project path that does not exist | `machine.yaml:9: project ai-core: path ~/gone does not exist` |
| a duplicate schedule | `machine.yaml:10: schedule drain is set twice (first at line 7)` |
| a schedule with both or neither of every and at | `machine.yaml:7: schedule drain needs every or at, not both` |

A token is any value that holds `glpat-`, `ghp_`, `gho_`, `ghs_`, `sk-ant-` or `xoxb-`. The core may not name a forge,
so a forge's fine-grained token is not caught by this scan; keep it under `spec.secrets` as a reference.

The parser reads a YAML subset: block maps, lists of plain values or of maps (`- name: x`), `[a, b]` lists, quotes
and comments. A list item opens a map only when its key is one bare word: `- echo done: ok` stays a plain value. Anchors, tags, `{}` maps and multi-line strings are refused with their line.

## Effective values and their source

`squad config <project> [--json]` prints each value the engine uses for the project, and where it came from:

| source | meaning |
|---|---|
| `project` | the project's squad.yaml, with its line |
| `machine` | machine.yaml, with its line |
| `env` | an environment variable |
| `state` | Python's state files, read until the cutover: `<p>/model.json` `workers`, `config.json` `max_workers` |
| `default` | none of the above |

Precedence, first wins:

- `workers.max` (the project cap): squad.yaml, `state` `<p>/model.json`, default 3.
- `machine.workers.max` (the machine cap): machine.yaml, `state` `config.json`, default 6.
- `machine.load.max`: env `SQUAD_LOAD_MAX`, machine.yaml, default 2 x the CPU count.

`squad run <project> <key>...` starts the cards with squad.yaml's `spec.worker.command`; without it each card is
refused with `refused <key>: bin/drain did not start (no worker command; set spec.worker.command in <p>/squad.yaml)`.

The queue reads the same three values on each pass. The machine cap counts the workers of every project, so it wins
over the sum of the project caps: two projects with cap 3 on a machine with cap 4 run 4 workers, not 6.

```text
$ squad config ai-core
name: ai-core (project /r/.claude/squad/ai-core/squad.yaml:4)
lead: "" (default)
merge.low: auto (default)
...
workers.max: 3 (project /r/.claude/squad/ai-core/squad.yaml:8)
machine.workers.max: 6 (default)
machine.load.max: 16.0 (default 2 x 8 CPUs)
```

`--json` prints one object: each key maps to `{"value": ..., "source": ..., "at": ...}`.
