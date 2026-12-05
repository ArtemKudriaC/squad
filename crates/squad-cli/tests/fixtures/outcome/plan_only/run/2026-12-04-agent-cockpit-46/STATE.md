## requirement
Make the timeline frame test and the palette keys test pass under a loaded test run, with the same strict limits (card body in REQUEST.md).
queue-card: test-load-flakes

## done_condition
The test run on main stops failing at random in the chat scroll speed test and the search palette keys test, so cards stop waiting on a red main that nothing broke. These pass: under the load main-health sees (the tests step beside a second `swift test` with its own --scratch-path), `swift test --filter 'scrollingTheWholeTimelineKeepsEveryFrameUnder16ms|keysTypeMoveOpenAndClose'` passes 10 times in a row; a new test or a changed wait proves each race is closed, red before the fix under the same load; the 16 ms frame limit and every assertion stay as strict as today; the tests step of the repo's `## Verify` exits 0 on the tree.. Evidence: default. Not verified: none.

scope: LOCAL

## assumptions
- The lead note (2026-12-04 21:50 Warsaw) names this card: work that is only UI tests stops at once.
- Both tests open a window, so the reproduction and every fix check need the machine the owner uses now.
- No worktree, no edit and no test run: the stop comes before step 1 of the work.
- The run dir stays for the run that resumes after a later lead note lifts the stop.

## state
needs-owner: hardware the owner uses the machine; UI tests, shots and bin/evidence run later

blocked: true
blocked: the lead note (2026-12-04 21:50 Warsaw) stops this UI-test-only card at once; no verdict until a later lead note lifts it.
