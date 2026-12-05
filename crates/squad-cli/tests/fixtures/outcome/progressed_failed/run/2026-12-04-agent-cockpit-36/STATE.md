## worktree
../.wt/agent-cockpit/2026-12-04-agent-cockpit-36
## requirement
Record the app's speed on the current main next to the run 2026-12-03-agent-cockpit-55 baseline, each limit marked, in one new doc; the guard first; never launch, quit or post to the owner's installed app; the machine load; the sermon channel scroll as a row or under not measured (card perf-baseline-0-5-1; REQUEST.md has the card body).
queue-card: perf-baseline-0-5-1

scope: LOCAL (existing scripts run as they are; the diff is one new doc)

## approach
approach: Reuse scripts/test-measure-guard.sh, scripts/bundle.sh and scripts/action-timing.sh unchanged on a bundle from origin/main 47bf6c5 (release 0.5.1), with run 55's `open` stand-in on PATH, because `open --env` drops the variables here and the scratch copy would read the owner's real data.

## done_condition
The owner sees the app's real speed on 0.5.1 next to the earlier baseline, in the repo, with each limit marked. These pass: the measurement script's guard passes (temp data dir, its own scratch copy on the port); the full measurement and the action timing run 3 times each on a bundle from current main; a new doc holds, per metric, the run 2026-12-03-agent-cockpit-55 median and worst, the new median and worst, the limit, and "over" yes or no; the diff is that one doc.. Evidence: default. Not verified: none.

## check
command: test -f docs/perf-baseline.md && grep -q '2026-12-03-agent-cockpit-55' docs/perf-baseline.md && grep -q '| over |' docs/perf-baseline.md && grep -q '^## not measured' docs/perf-baseline.md && grep -qi 'sermon channel scroll' docs/perf-baseline.md && grep -qi 'load average' docs/perf-baseline.md

## assumptions
- At the start, the last fetched origin/main was a5f8b19 (0.5.0). During the run, origin/main moved to 47bf6c5 (release 0.5.1). I timed a5f8b19 first (measure/a*.out, b*.out), then built 47bf6c5 in a separate detached worktree and timed it again (measure/v051/). The doc reports 47bf6c5 only.
- The owner's installed app (pid 32472) holds port 7421 for the whole run. The full measurement quits the installed app before its port check, and the app has no other port. The card forbids a quit. So I did not run the full measurement. Stop I would have made: ask the owner to quit the app for about 15 minutes.
- `open --env` drops the variables in this run (a probe app saw an empty COCKPIT_DATA). The click timing then starts its scratch copy on the owner's real data. I put run 55's `open` stand-in on PATH; it refuses a start without COCKPIT_DATA.
- The first-run screen ("Connect brain") is new in 0.5.x, and the click script does not pass it: run 1 of the clicks failed "no composer". The `open` stand-in now sets `firstRunDone` in the scratch data. The click script itself is out of scope (scripts/** is locked); a follow-up card fixes it.
- The load average was 10.2 to 15.8 during the counted 0.5.1 runs (other runs' swift tests). Run 55 dropped runs above 10. I kept these: waiting for a quiet machine has no end time. The doc says the gap may come from the load.
- No screen changed, so no design-critic pass: the diff is one markdown doc.
- The scripts have no scroll command (ax and window probe: press, set, time, texts, ping only). The sermon channel scroll goes under `## not measured`.

## worktree
../.wt/agent-cockpit/2026-12-04-agent-cockpit-36

needs-owner: permission the full measurement needs the owner's installed app closed (it holds port 7421, and the script quits it); the card forbids a quit, so its rows say not measured.

## setup
- Guard: scripts/test-measure-guard.sh on a5f8b19, exit 0, all four cases ok (measure/guard-test.log).
- Bundle: scripts/bundle.sh at a5f8b19, exit 0, ad-hoc (measure/bundle.log).
- 0.5.1 bundle: scripts/bundle.sh at 47bf6c5, exit 0, 10.69 MB (measure/bundle-051.log, v051/size.out); guard test on 47bf6c5 exit 0 (measure/guard-test-051.log).
- Clicks and Board open on 0.5.1: 3 runs each, 2026-12-04 20:35 to 20:39 local, load average 10.2 to 15.8 on 16 cores (measure/v051/). An earlier set at load 19.1 to 20.4 is in measure/v051-hiload/.
- Receipts: v051/port-before.txt and port-after.txt (pid 32472 on 7421, no timing message in the owner data), v051/open-env-probe.txt (open --env gave an empty COCKPIT_DATA).
- The owner's app kept pid 32472 the whole run; its data folder has no timing message.

## done
- guard test, bundle, clicks x3, Board open x3: runs/2026-12-04-agent-cockpit-36/measure/
- speed doc beside the run 55 baseline: docs/perf-baseline.md

## why
Speed table for 0.5.1
The owner wants to see if the app got slower since the last baseline, and called the channel scroll slow.
Now the repo keeps the click and Board times next to the earlier numbers, with each limit and what could not be measured.

## risk
low: one new document; no code, data or config changes.

## behaviour
- The repo now holds a speed table: each timed click and the Board open, old and new, with its limit and an over mark.
- The table lists what this run could not measure and why: the full measurement, the channel scroll, the signposts.

## state
none

## title
docs(perf): record 0.5.1 click speed beside the 0.4 baseline

blocked: true
blocked-reason: the full measurement (3 runs) needs the owner's installed app closed: it holds port 7421 and the script quits it first; the card forbids a quit. Everything else is done and green.
