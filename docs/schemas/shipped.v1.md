# squad.shipped/v1: the merge request of one run

The pipeline's `ship` command writes `<runs>/<task_id>/SHIPPED.json` once it opened a merge request
(`spec.pipeline`, [config](../config.md)). squad reads `mr_url` from it to follow the merge request until it merges.
The check is `squad_core::schema::shipped_mr_url`; in this release only the tests run it, and the card squad-rs-pipeline-runner applies it where squad reads the file.

| field | type | rule |
|---|---|---|
| `schema` | text | optional; when present, `squad.shipped/v1` |
| `task_id` | text | not empty |
| `branch` | text | not empty: the branch the merge request comes from |
| `commit` | text | not empty: the commit that was shipped |
| `mr_url` | text | not empty: the merge request URL |
| `ts` | text | UTC time `YYYY-MM-DDTHH:MM:SSZ`: when the run shipped |

Any other field is allowed and kept. The built-in pipeline with `spec.ship.merge: rules` adds `risk` (`low`, `medium`
or `high`, worked out by code), `risk_why` (one line), `target` (origin's default branch), `merge_state` (`merged` or
`held`) and `merge_why`. The default pipeline's `bin/ship-run` writes this shape today, with more fields
(`repo`, `base`, `merge_state`, `risk`, ...).

## Examples

Valid:

```json valid
{
 "schema": "squad.shipped/v1",
 "task_id": "2026-12-04-app-1",
 "branch": "feat/add-export",
 "commit": "7c5a081993c316380a91b680e4d33bd1746c030d",
 "mr_url": "https://forge.example/app/pull/12",
 "ts": "2026-12-04T11:07:42Z"
}
```

Invalid (no `mr_url`):

```json invalid
{
 "task_id": "2026-12-04-app-1",
 "branch": "feat/add-export",
 "commit": "7c5a081993c316380a91b680e4d33bd1746c030d",
 "ts": "2026-12-04T11:07:42Z"
}
```
