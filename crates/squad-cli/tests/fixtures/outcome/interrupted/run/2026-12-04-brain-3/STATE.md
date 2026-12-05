## worktree
../.wt/brain/2026-12-04-brain-3

## requirement
Part of the Rust squad MVP (owner, 2026-12-03): replace Python `bin/squad run` for brain as fast as possible, with a real queue. Plan: ../brain/reports/2026-12-03-squad-repo-plan.md. It replaces the earlier squad-cutover card, which deleted Python in one step.

Lead notes. The install is `cargo install --git https://github.com/ArtemKudriaC/squad --rev <commit>` (or a release binary); the merge request pins the commit. The flag ships off; the owner turns it on.

Up to the merge request. The owner merges.

queue-card: squad-cutover-flag

## done_condition
Until this card brain schedules and starts cards with the Python squad. After it, with the flag on, `bin/squad run`, status and the scheduler tick use the Rust binary and its real queue, while every other subcommand stays Python on the same state dir. Python stays the fallback for one week; squad-python-run-removal removes it after that. These pass: (1) bin/test-squad-contract replays every run, status, queue and lease fixture against the installed binary and against Python; both green. (2) With the flag on (brain's squad.yaml spec.rust: true, or env SQUAD_RS=1), `bin/squad run`, `bin/squad status` and the revive tick call `squad` with brain's paths; a test shows the binary was called (a stub binary records its argv). (3) With the flag off, or the binary missing, Python runs as today and one stderr line says why. (4) .claude/hooks/squad-lease.sh calls the binary when the flag is on, with no Python start; one measurement of 50 hook calls before and after, median and p95, in the merge request. (5) Other subcommands (tell, end, board, lead, decide and the rest) stay Python and work on the same state dir while the binary schedules. (6) brain's squad.yaml and the Mac's machine.yaml exist, `squad doctor` passes on this machine in a test with the fake manager. (7) Run ids stay unique with the flag on: a card the binary starts gets a run id that no runs/ dir, no metrics/tasks.jsonl row (local or origin/main), no worktree ../.wt/<repo>/<id> and no branch already holds; two cards started in one tick get two ids (the bin/new-run rule of card new-run-unique-ids, asserted through the binary's start path). (8) A worker with a live child process at any depth below its worker command keeps its lease with the flag on: a heartbeat renews it every 60 s while the child runs (bin/evidence, a verify step, a review wait, the drain's own steps after claude ends), up to the heartbeat cap; the quiet watch counts a live child as alive and stops a worker only when no child runs and nothing was written for 30 minutes; a worker running a 20-minute verify step (time scaled) keeps its lease (the Python rule of card squad-e2e-heartbeat-red). (9) Existing queued cards carry over with no manual migration: on a state dir written only by the Python squad, with one card file in .claude/squad/brain/cards/ and its worker record `status: queued` with Python's hold, reason and queued_at and no queue.json, the first `squad tick` with the flag on lists that card in `squad status` with its blocker, starts it once the blocker clears, and keeps the card's priority: and queued_at order; it writes no second worker record and no second queue entry, and the Python record stays readable by Python, so a flag-off fallback still sees the card. A card file with no worker record is listed in `squad status` as orphaned, never silently skipped. bin/test-all --pr origin/main green.. Evidence: cmd bin/test-squad-contract; cmd bin/test-all --pr origin/main. Not verified: external: the first live night with the flag on (the owner turns it on after merge).

## scope
COMPLEX: brain bin/squad and the hook, plus the squad repo's binary.

## assumptions
- STOP (blocked): second attempt, squad faee0b7: the contract replay gives 7 the same, 32 differ; `run` and `watch` are not in the CLI, so items (1) and (2) cannot pass (BLOCKED.md).
- STOP (blocked): the binary rejects `spec.rust` in squad.yaml ("unknown key spec.rust"), so done item (2)'s squad.yaml flag needs a Rust change first.
- Fixed since the first attempt: squad PR 13 makes `squad tick` take Python-queued cards and list orphans (item 9); squad PR 12 fixes the heartbeat (item 8).
- STOP (blocked): the CLI has no `run <project> <key>` subcommand (Engine::run is not exposed), so `bin/squad run` with the flag on has no binary command to call.
- STOP (outside brain): item (6) needs an installed binary and `squad apply` on this Mac (doctor fails today); both are outside brain and the target repo (CLAUDE.md rule 9). This run also cannot reach GitHub (git fetch and gh fail), so `cargo install --git ... --rev` cannot run and the pin cannot be checked against the squad main after the doctor merge.
- No edit in the worktree: a flag wiring alone fails items (1), (2), (6), (9) and gets an UNMET verdict; it waits for the Rust fixes.

- Third attempt: no ship-intent.json. The drain reads all-met with no merge request as a failure; that failure is the true outcome here.

## state
blocked: squad faee0b7 still lacks `run` and `watch`; details in runs/2026-12-04-brain-3/BLOCKED.md.

## title
feat(squad): call the Rust squad binary for run, status, tick and lease behind a flag

blocked: true
reason: squad faee0b7 has no `run` or `watch` CLI and refuses spec.rust; `squad doctor` fails on this Mac until the owner runs `squad apply` (BLOCKED.md).
