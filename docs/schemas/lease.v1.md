# squad.lease/v1: a worker's lease

A running worker holds a lease: `<state>/<project>/leases/<key>.json`. While the lease is in time, `squad tick` leaves
the worker alone; once it runs out with no sign of work, the tick stops the worker and puts its card back in the queue.
The check is `squad_core::schema::lease`; in this release only the tests run it, and the card squad-rs-pipeline-runner applies it where squad reads the file.

## The file

| field | type | rule |
|---|---|---|
| `until` | text | UTC time `YYYY-MM-DDTHH:MM:SSZ`: the lease runs out then |
| `at` | text | UTC time: when the lease was written |
| `by` | text | optional; `heartbeat` when the tick renewed it, absent when the worker's own step wrote it |
| `step` | text | optional UTC time: the worker's last own step, kept through heartbeat renewals |

## Who writes it

- **The lease hook** (`spec.pipeline.hooks.lease`, default `squad lease {project} {key}`) runs before and after each
  tool call of the worker. It reads one JSON event on stdin, `{"hook_event_name": "PreToolUse"|"PostToolUse",
  "tool_input": {"timeout": <ms>}}`, and writes `{until: now + lease, at: now}`. A `PreToolUse` with a `timeout` adds
  that timeout, at most 600 s, to the lease. After a `PostToolUse` it prints the worker's pending news, if any, as
  `{"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": "<news>"}}`; else it prints nothing.
- **The heartbeat** (`squad tick`): when a lease ran out but the worker still shows work (a live child process at
  any depth below the worker command, or a fresh session transcript), the tick renews it for 300 s as
  `{until, at, by: "heartbeat", step}`. It stops renewing once `step` is older than the heartbeat cap (3600 s): a
  worker with no own step for that long loses its lease.

## Examples

Valid (a heartbeat renewal):

```json valid
{
 "until": "2026-12-04T12:05:00Z",
 "at": "2026-12-04T12:00:00Z",
 "by": "heartbeat",
 "step": "2026-12-04T11:40:00Z"
}
```

Invalid (`until` is no UTC time):

```json invalid
{
 "until": "in five minutes",
 "at": "2026-12-04T12:00:00Z"
}
```
