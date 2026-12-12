# Changelog

All notable changes to this project are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased

### Fixed

- `squad history`, `post`, `read`, `react` and `resolve` know an old thread whose file is named like a tell stamp (`20261210T110339-16776`, with a capital letter): the id is known when it is letters, digits and `-` and `<p>/threads/<id>.events.jsonl` is exactly one of the folder's file names.
- Built-in pipeline acceptance tests wait for the watcher to exit before counting agent calls, remove their temp directory when they pass, and CI clears temp directories older than 90 minutes on the self-hosted runner.
- Built-in pipeline ship picks `gh` or `glab` by the repo's origin (the rule `squad ship` uses), not the first one on PATH, so a GitLab repo gets a merge request on a machine with both; when that CLI is missing the card ends `verified` naming it to install.

### Changed

- `squad schedule <p> add ... --thread <t>` stores the thread the message is posted in; a lead or coordinator must give a known thread (the same `squad-lead-thread` refusal as `post -`), so a schedule cannot open a new thread.
- A lead or coordinator can no longer open a thread with `squad post <p> -`: it exits 1 with `ERROR [squad-lead-thread]` before anything is written, because only the owner or the chief opens a topic. The owner, workers and other callers keep `-`.

### Added

- `squad chief ask <text> --attach <file>` (repeatable): the file's text goes into the chief's prompt after the question, as a block named by file name; a missing, non-UTF-8, over 64 KB (200 KB in all) or secret-holding file exits 1 before the agent starts; the stored turn gets `attachments: [{name, bytes}]` (only when files were attached) and `squad chief history --json` returns it; in remote mode the client refuses `--attach` like `post --attach`.
- `squad ask <p> <question> --thread <t>`: the question also goes into the thread as a `message` event from the caller, with `mentions: ["owner"]` and `ask: {id, options, default}` for an app to draw as buttons; the feed line gets `thread` (only with the flag), an unknown thread exits 1 and writes nothing, and `squad answer` on such an ask posts the owner's answer into the thread with `answers: "<id>"`.
- Built-in pipeline strict gates (`spec.test.diffGates: true` in squad.yaml, default off): after the checks squad reads `git diff` against the base commit and refuses new suppressions (`eslint-disable`, `@ts-ignore`, `noqa`, `type: ignore`, `nolint` and the like), disabled or focused tests, changes to linter, type-checker and test-runner config files (allowed by listing the file in the card's `touches:`), and removed or commented-out assertions (allowed by `removes: true` on the card); each finding names the file and line and goes back to the worker in the existing fix rounds as a `gate:diff` criterion.
- Built-in pipeline red then green for new tests (`spec.test.redGreen: true`, default off, plus `test_files:` with a `{files}` placeholder in the repo file): when the worker adds or changes test files and all checks are green, squad runs only those files on the base commit in a temporary worktree; passing there fails the gate and the worker is told its tests do not reproduce the problem; no `test_files:` command records `not-verified`; `category: refactor` skips it.
- Built-in pipeline one risk-scored AI review (`spec.ship.review: risk`, default `off`): a large or sensitive change, a change with a criterion not met, or a card that used both fix rounds gets one read-only, fresh-session review (`--system-prompt` from the overridable `reviewer.md` template, `--tools Read,Grep,Glob`, no user plugins, connectors, skills or user settings, the card and the diff on stdin, a JSON answer checked against a schema); squad drops findings below confidence 80 or outside the diff and keeps at most 5. They, `AI review: no blocking issues`, or a note that it did not run go in a separate block of the pull request body, `review` and `review_why` go in the worker record, and a failed review never fails the card.
- Built-in pipeline telemetry (`spec.telemetry.enabled: true` in squad.yaml, default off, optional `spec.telemetry.file`): each finished card appends one JSON line with phase timings, a breakdown of every check run, and per `claude -p` call duration, API time, turns, tokens and cost; `squad telemetry <project> [--last <n>]` prints the outcomes, the median and p90 run time, each phase's share and the slowest checks. It only observes and never fails a card.
- Built-in pipeline works in the card's repo (`spec.worktree: repo` in squad.yaml, default `root` keeps the project root): when the card's `repo:` (or the only `spec.repos` entry) is a sibling folder of the project root, the worktree, worker, checks, commit, push, pull request and merge check all run in that repo, run files stay under the project root, and a repo with no checkout ends the card `failed` naming the path.
- `squad history <project> <thread> [--since <n>] [--json]` prints one thread's (or card's) events with a `last` cursor, `squad chief history [--since <n>] [--json]` prints the chief's turns and drafts, and `squad inbox <project> --json` lists the messages sent to a lead with their read state without marking them read; all are read only, allowed for an agent, on the remote allow-list and forwarded, so an app in remote mode no longer needs the state files. Secret-looking tokens in the texts are replaced by `[secret removed]` (the same scrub as intake, now `secrets::scrub`).
- On a server, a call that arrives through `squad remote-serve` puts machine.yaml `spec.path` in front of its PATH, so `squad status --json` finds `claude` and returns the leads' `pid`, `status`, `alive`, `login` and `since` instead of null.
- `squad chief memory --forget-id <id>` drops a note by a stable id (16 hex digits, derived from the note's text), and `squad chief memory --json` adds `notes: [{id, text}]` beside the unchanged `memory` list, so an app no longer removes the wrong note when a chief turn shifts the line numbers.
- Built-in pipeline merge by rules (`spec.ship.merge: rules` in squad.yaml, default `off` keeps open-and-wait): squad works out the run's risk by code (`high` when a criterion is not met, `low` for a fully met change of at most 200 lines in 10 files, else `medium`), records `risk` and `risk_why` in the worker record and `SHIPPED.json` and in the pull request body, then applies the repo file's `merge:` rules (owners, hold, max_risk, CI) and merges when they all pass.
- Built-in worker prompt, test first (`spec.agent.testFirst: true` in squad.yaml, default `false`): adds one line asking for a test that fails for the card's reason before the change, run until it passes, and no other new tests; left out for `docs` and `ops` cards; the prompt is unchanged when off.
- Built-in pipeline repo checks (`spec.test.steps: repo` in squad.yaml, default off): after the worker exits squad runs the `verify:` steps of the project's repo file in the worktree, applies its `protected:` and `immutable:` globs, writes one verdict criterion per step, and gives only the failed steps back to the worker in fix rounds; a missing repo file is `met-with-unverified`; setting it with `spec.test.command` is a validation error.
- Built-in pipeline pull request body in four sections (`spec.ship.body: sections` in squad.yaml, default `default` keeps today's body): What and why (the worker's own summary block, else the card's title and behaviour), How to check, Risks / what to watch, Details; assembled by squad with no extra model call.
- Built-in pipeline fix rounds (`spec.test.fixRounds` in squad.yaml, 0 to 2, default 0): when the test command fails, squad resumes the worker's session with the command and the last 80 lines of its output, then runs the test again; `fix_rounds` is written to the worker record and `verdict.json`.
- Remote squad, client side (ADR-0011): `spec.remote` in machine.yaml (`host`, `user`, `port`, `identity`) makes the local `squad` send each allow-listed command to the server over the system `ssh` and relay its stdout, stderr and exit code; `--body-file <path>` is read locally and sent, `post --attach` is refused, `squad --local <args>` skips the forward, and a command that runs only on the server (`watch`, `work`, `apply`, `chief wake`) is refused with the reason. `squad remote [--json]` (local, any caller) reports whether remote mode is on and whether the device key exists. `squad pair <name> [--json]` makes the device key and prints the `squad devices add` line to paste on the server. docs/config.md has the steps under Run squad on a server.
- Remote squad, server side (ADR-0011): `squad devices [add <name> <public key> | rm <name>]` pairs a device by writing a forced-command line to `~/.ssh/authorized_keys` and lists devices with their last call; `squad remote-serve --device <name>` runs one allow-listed call from a JSON request on stdin, as the owner or as an agent by the request's `agent` field.
- Contributing rule: a feature that runs by itself is switched by a key in `squad.yaml` or `machine.yaml`; a test refuses a new `SQUAD_*` environment switch.
- Review loop (`spec.review.loop: true` and `maxRounds` in squad.yaml, off by default): the lead gets a waiting card's open merge request comments from collaborators as untrusted data in a fix round, at most `maxRounds` (default 2) rounds, then the owner is asked; `squad show <project> <card> --json` prints the last read (description, comments, image links, rounds).
- `squad snapshot --json`: every project, lead, card, queue, ask and thread head in one call, for an app's first paint. Thread heads are in `projects[].status.threads` only, and a card field longer than 300 characters is left out and named in the card's `long`.
- `squad now <project> [<text>]`: a lead writes a one-line status of what it does now; `squad status --json` returns it as `now`.
- `squad queue move <project> <key> --top|--before <key>|--after <key>` reorders a project's queue, and the tick starts cards in that order.
- `squad update [--check] [--json] [--source <git url>]` installs the newest squad from its git repository.
- A channel has a default responder (`squad channel <name> --responder <project>`): an owner message that mentions nobody goes to that project's lead. `@<project>` in a post routes it to that lead.
- `squad card new | edit | archive | rm | show | list` write and read cards with `--json`; cards gain `effort` and `jira` fields, and intake keeps a Jira issue key in `jira:`.
- `squad chief ask <text>` answers from squad's state and may draft messages to leads; `squad chief send <draft-id>` sends one through `squad tell`. `ask` alone never messages a lead.
- The chief keeps goals (`squad chief goals`, owner only) and a short memory (`squad chief memory`), and `squad chief wake` is its heartbeat; a watch pass starts it when machine.yaml `spec.chief.wakeMinutes` is 15 or more. `spec.chief` also has `enabled`, `memory` and `timeoutSeconds`; `squad chief status` prints them. Off by default.
- `squad commands --json` also lists squad's own commands an app may call, with `source: "squad"`.
- `docs/integrations/app-contract.md` covers every command an app calls (arguments, `--json` shape, exit codes) and lists the files it may watch; `squad commands --json` also lists `unread`, `react`, `resolve`, `settle`, `snooze`, `schedule`, `sources` and `doctor`.
- The `squad` binary: cards, workers, leases, the queue and its tick, the watch, status, config as code
  (`validate`, `plan`, `diff`, `apply`), `setup` and `doctor`.
- `pipeline: builtin`: a repo with only a `squad.yaml` and its cards runs a card end to end, from the agent to a
  pull request.
- `spec.pipeline`: a repo can plug in its own run, verdict and ship commands. The files they exchange have
  versioned schemas in `docs/schemas/`.
- Dual license `MIT OR Apache-2.0`, contributor and security docs, and a CI check for personal paths.

### Fixed

- A call that arrives over ssh found no state: `squad remote-serve` starts in the home folder, and now enters the folder of the project the call names (else the first of `spec.projects` in machine.yaml) when `SQUAD_ROOT` is not set. The first project name in the call decides; a call that names none (`snapshot`, `needs-you`) sees only the state folder of the first project, so projects kept under different state folders are not merged. A machine.yaml that does not parse or a project path that is missing is refused with that reason. The state folder found at or above that project path is used even when another one sits above the squad binary.
- `squad update` over ssh: cargo gets a `git@host:path` source as `ssh://git@host/path`; it refused the short form, so the ssh fallback never installed.
- `squad update` validates its source (https, ssh or `git@host:` only, never an option), and an agent may only run `--check` with the default source.
- `squad chief ask` is the owner's; a `wake` from an agent runs only as the watch's own heartbeat; a wake writes no memory; the state digest reaches the chief as fenced untrusted data; dropped drafts are reported.
- `squad card rm` is the owner's, and an agent cannot edit or archive a card whose worker has not finished; control characters are refused in card values.
- `squad now <project>` with no text prints the line instead of clearing it; `--clear` clears it.
- Review loop: GitLab comments count only from members with Developer access or more; only https image links are kept.
- `squad status` no longer rewrites (and flushes to disk) an unchanged `journal-sync.json` once per worker; on a
  project with 420 workers it takes 0.34 s instead of 1.28 s.
- `squad snapshot`, `squad status` and `squad needs-you` read each state file once per run (a cache behind the `Store` port) and parse JSON strings faster; on a copy of real state `snapshot` takes about 0.6 s instead of 1.2 s and `status <project>` 0.17 s instead of 0.32 s.
- `squad status` reads `journal-sync.json` once and takes its lock only when a worker's status, step or merge request changed, instead of one lock per worker.
- `squad status <project>` and `squad snapshot` no longer rewrite `state.json` when only its `updated` time changed, so an app that watches the file does not loop.
- `squad status` and `squad snapshot` check a live lead's login by reading only the last 64 KB of its session transcript, once per lead per command, instead of the whole file twice.
- Review loop: a watch pass reads at most 5 merge requests (the card read longest ago first), so many waiting cards no longer hold a pass for serial forge calls.
