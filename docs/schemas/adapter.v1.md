# squad.adapter/v1: how squad asks an adapter command

An adapter is a command, such as the pipeline's `forge` (`spec.pipeline.forge`, [config](../config.md)). squad starts
it once per call and writes one JSON request to its stdin. The check is `squad_core::schema::adapter_request`; in this release only the tests run it, and the card squad-rs-pipeline-runner applies it where squad reads the file.

## The request

| field | type | rule |
|---|---|---|
| `contract` | text | `squad.adapter/v1` |
| `role` | text | `AgentRunner`, `Executor` or `Forge` |
| `op` | text | not empty: the operation |

The op's own fields sit next to `contract`, `role` and `op`.

## The answer

- The adapter writes one JSON answer to stdout and exits 0. The answer is an object, or `null` where an op says so.
- Bad input or a failed op: exit 1 and `{"error": "<text>"}`.
- An unknown contract version, role or op, or a request that is no JSON object: exit 2 and `{"error": "<text>"}`.
- An error text names the field, never a value from the environment.
- squad gives an adapter 30 s; a slower one counts as no answer.

## Forge ops

| op | request fields | answer |
|---|---|---|
| `mr-state` | `url`, `cwd` (optional: the repo directory) | `{"state": "open"\|"merged"\|"closed"\|null}`; `null` when the forge could not be read |

squad reads only `state`. A card whose merge request answers `merged` counts as done.

## Examples

Valid:

```json valid
{"contract": "squad.adapter/v1", "role": "Forge", "op": "mr-state", "cwd": "/src/app", "url": "https://forge.example/app/pull/12"}
```

Invalid (an unknown contract version):

```json invalid
{"contract": "squad.adapter/v2", "role": "Forge", "op": "mr-state", "url": "https://forge.example/app/pull/12"}
```
