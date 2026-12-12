# squad.verdict/v1: the verdict of one run

The pipeline's `verdict` command writes `<runs>/<task_id>/verdict.json` (`spec.pipeline`, [config](../config.md)).
squad reads it to decide whether a run may ship. The check is `squad_core::schema::verdict`; in this release only the tests run it, and the card squad-rs-pipeline-runner applies it where squad reads the file.

| field | type | rule |
|---|---|---|
| `schema` | text | optional; when present, `squad.verdict/v1` |
| `task_id` | text | not empty |
| `overall` | text | `met`, `met-with-unverified` or `unmet` |
| `criteria` | list | each item `{name, status, why}`: `name` not empty, `status` `MET`, `UNMET` or `not-verified`, `why` an optional text |
| `not_verified` | list of texts | optional |
| `fix_rounds` | number | optional; the built-in pipeline writes it when `spec.test.fixRounds` is above 0: the fix rounds that ran |

The built-in pipeline with `spec.test.steps: repo` writes one criterion per `verify:` step, named like the step, and `gate:protected` or `gate:immutable` for a control file the worker touched ([config](../config.md#pipeline-builtin-a-repo-with-no-other-tooling)).

Any other field is allowed and kept.

- `met` and `met-with-unverified` let the run ship; `unmet` does not.
- For one release squad also reads `all-met` as `met` and `all-met-with-unverified` as `met-with-unverified`, the
  names the default pipeline's `bin/verdict-json` writes today. After that release only the v1 names pass.
- Any other `overall` (for example `blocked`) fails the schema, and squad treats the run as not passing.

## Examples

Valid:

```json valid
{
 "schema": "squad.verdict/v1",
 "task_id": "2026-12-04-app-1",
 "overall": "met-with-unverified",
 "criteria": [
  {"name": "verify", "status": "MET", "why": "3 step(s), every one exit 0"},
  {"name": "ui", "status": "not-verified", "why": "no simulator"}
 ],
 "not_verified": ["ui: no simulator"]
}
```

Invalid (`overall` is no v1 name):

```json invalid
{
 "schema": "squad.verdict/v1",
 "task_id": "2026-12-04-app-1",
 "overall": "passed",
 "criteria": []
}
```
