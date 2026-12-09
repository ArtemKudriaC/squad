# ADR-0009: squad-d serves the Engine API over a local Unix socket, without an async runtime

- Status: Proposed
- Date: 2026-12-09

## Context

Today every pass is a new process started by the service manager, and clients such as Agent Cockpit poll the CLI. A
long-running process could react to events (a state file change, a socket call) instead of a timer, and serve clients
without a process per call. Nothing of this is built ([engine.md](../engine.md#plan-the-squad-d-daemon)).

## Decision (proposed)

`squad-d` is one long-running process per machine. It runs the reconcile pass (today's `watch`) on a timer and on
events, and serves the same Engine API over a local Unix socket: HTTP/JSON, one route per `Api` method. The socket has
mode 0600 in a directory only the owner reads; there is no TCP port. It uses `std::os::unix::net::UnixListener`, one
thread per connection, and no async runtime. The CLI calls the Engine in-process, or forwards to the socket when
`squad-d` runs; either way one writer per project holds `run.lock`.

## Consequences

- Clients get one stable API instead of parsing CLI output.
- No new dependency; if a small HTTP reader is not enough, adding `tiny_http` is its own decision.

## Alternatives considered

- A TCP port on localhost: reachable by any local user and process.
- An async runtime (tokio): a large dependency for a handful of connections.
