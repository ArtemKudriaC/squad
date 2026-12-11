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
| `mr-states` | `urls` (a list; no `cwd`: the urls can name several repos, so the adapter reads each forge from its url) | `{"states": {"<url>": "open"\|"merged"\|"closed"\|null}}`; a url left out counts as not read |

| `mr-review` | `url`, `cwd` | `{"description": text, "comments": [{"id", "author", "body", "path", "line", "at", "resolved"}]}`; only exit 2 (unknown op) makes squad read the forge with `gh` or `glab` itself; any other exit is no review |

squad reads only `state` of the first two. A card whose merge request answers `merged` counts as done.

The watch asks `mr-states` once per pass for every url it waits on. An adapter that answers it with exit 2 (an
unknown op) gets one `mr-state` per url instead, each one counted in the budget (engine.md, Forge budget).

A forge rate limit, for either op: `{"error": "rate-limit", "reset": <epoch seconds>}`, with any exit code. The
answer may also carry the `states` read before the limit; squad applies them. squad then sends no forge request
before `reset` and does not retry.

## Examples

Valid:

```json valid
{"contract": "squad.adapter/v1", "role": "Forge", "op": "mr-state", "cwd": "/src/app", "url": "https://forge.example/app/pull/12"}
```

A batch read:

```json
{"contract": "squad.adapter/v1", "role": "Forge", "op": "mr-states", "urls": ["https://forge.example/app/pull/12", "https://forge.example/app/pull/13"]}
```

Invalid (an unknown contract version):

```json invalid
{"contract": "squad.adapter/v2", "role": "Forge", "op": "mr-state", "url": "https://forge.example/app/pull/12"}
```
