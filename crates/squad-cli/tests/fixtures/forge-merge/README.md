# forge-merge fixtures

`compaction-diff-check-2` is the app record of 2026-12-03 as it stood before the owner cancelled it on
2026-12-04 ("superseded: app PR 134"): its run failed (verdict unmet), then it shipped PR 134, which merged.
The `.journal` file holds its card's journal lines up to then; the test copies it to the card's journal path.
The `digest` and `cost` fields and the absolute `card` path are left out; the watch reads none of them.
