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
  - name: morning-digest
    at: "07:30"                     # HH:MM, local time
    command: bin/morning-digest     # a string is split on spaces
  projects:
  - name: ai-core
    path: ~/IdeaProjects/ai-core    # ~/ is $HOME; a relative path is read from this file's directory
  secrets:
    SLACK_TOKEN: keychain:squad-slack
```

`spec.schedules` and `spec.projects` are checked here; `squad setup` installs the schedules (a later card).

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
