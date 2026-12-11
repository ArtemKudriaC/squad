# ADR-0011: A remote squad is reached over ssh, and each device is paired by its own key

- Status: Proposed
- Date: 2026-12-11

## Context

Squad runs on one machine. State is files under the state directory, written under `flock`
([ADR-0008](0008-state-is-files-with-flock.md)); a card, its worker record and its worktree live on the machine that
started it, and there is no command to hand one to another machine
([app-contract.md](../integrations/app-contract.md)). A lock does not hold across machines, so two machines that share
one project through git can take the same card twice.

The owner wants squad on a server that keeps working when the laptop is closed, and wants to drive it from Flagship
(the desktop app) on the laptop. A phone is out of scope for now.

Three facts shape the choice:

- Every read and every action already goes through the CLI with `--json`. A client needs nothing but a way to run
  `squad <args>` on the server and get stdout, stderr and the exit code back.
- Squad tells the owner from an agent by the calling process: Claude Code's environment variables or a `claude`
  ancestor (`SystemOps::agent`). The docs call this best effort. Over a network there is no calling process to look at.
- Squad supports Linux (bubblewrap jail, secrets from the environment, systemd schedules through `squad setup`), so
  the server needs no new platform work.

## Decision (proposed)

**1. One machine owns the state.** The server runs the watch, the workers and the chief, and holds every state file.
The laptop holds none. Nothing is synchronised between machines.

**2. The transport is the system `ssh`.** A new optional block in `machine.yaml` on the client, validated like every
other key ([ADR-0007](0007-config-as-spec-resources.md): unknown fields refused, documented in `docs/config.md` with a
fixture):

```yaml
spec:
  remote:
    host: squad.example.net   # absent: squad works locally, as today
    user: squad               # default: the local user name
    identity: ~/.config/squad/device_ed25519
```

With `spec.remote.host` set, the CLI sends the call to the server and relays stdout, stderr and the exit code
unchanged. It keeps one connection open between calls (ssh `ControlMaster`, its socket in a directory of mode 0700),
so a call does not pay for a new login. `squad --local <args>` skips the forward. Flagship needs no transport of its
own: it keeps calling the local `squad`. The forward and the server entry point live in squad-adapters, behind the
thin CLI.

**3. The request travels on stdin, not in the ssh command line.** ssh joins a command's arguments into one string,
which loses spaces, quotes and newlines. So the client always runs the same fixed remote command and writes the
request to stdin: one JSON line `{"v": 1, "argv": [...], "agent": true|false}`, then the call's own stdin bytes. The
server never parses `SSH_ORIGINAL_COMMAND` and never starts a shell. A request with no header line, a bad one, or an
unknown `v` is refused. An argument that names a local file (`--body-file <path>`) is read on the client and sent as
`--body-file -`; a call with any other local path is refused on the client with the reason. Which arguments are
paths is one column of the allow-list table in point 5, so the client and the server read the same list.

**4. A device is paired by its own ssh key.**

- On the device, the owner runs `squad pair <name>`. It creates an ed25519 key at `spec.remote.identity` (with
  `ssh-keygen`) and prints one line: the name and the public key.
- On the server, the owner runs `squad devices add <name> <public key>`. The name must match `[a-z0-9-]{1,32}`; the
  key must be exactly `ssh-ed25519` and one base64 field, and any comment is dropped. Squad then writes one line to
  the squad user's `authorized_keys`, tagged `squad-device:<name>`, with `restrict` and a forced command that names
  the squad binary by its absolute path: `command="/abs/path/squad remote-serve --device <name>"`. The key can start
  nothing but that command: no shell, no terminal, no port forward. The file is rewritten atomically under a lock,
  mode 0600, and squad changes only the lines it tagged.
- `squad devices` lists the paired devices with the time of their last call. `squad devices rm <name>` removes the
  line.
- `pair`, `devices add` and `devices rm` are the owner's: an agent caller is refused, like `card rm` today, and none
  of them can arrive through a remote call. Without this an agent on the server could pair a key of its own.

**5. `squad remote-serve` is the only remote entry point.** For every call it:

- checks that its device is still in the list, so a removed device is refused on its next call even when its
  connection is still open (a call that is already running finishes);
- refuses an interactive login (no request on stdin);
- runs only commands on an allow-list kept in one table in [app-contract.md](../integrations/app-contract.md): the
  reads and the owner's everyday actions (cards, queue, answers, the chief's ask, send, goals and memory). It refuses
  the machine-level and long-running ones: `update`, `setup`, `doctor`, `apply`, `gc`, `work`, `watch`, `tick`, `run`,
  `chief wake`, `pair`, `devices`, `remote-serve` itself, and `--local`.

**6. Who is the owner.** A paired device carries the owner's authority: that is what pairing means. On the server a
remote call has no Claude Code ancestor, so the process check says nothing; the only agent signal is the `agent` field
of the request, which the client sets from today's check of its own caller. With `agent: true` the server applies the
agent limits (no `chief ask`, no `card rm`, no `chief goals <text>`, and so on).

This is best effort, like the local check, and the record does not promise more: any process of the same user on the
laptop that can read the device key or reach the open connection's socket can send `agent: false` and pass as the
owner. Keeping a device key where agents cannot use it (a hardware-backed key that asks for a touch) is a later
decision; nothing here depends on it. A local call on the server is judged as today.

**7. Clients poll.** A remote client cannot watch state files, so Flagship polls `squad snapshot --json`. A change
stream is left to [ADR-0009](0009-squad-d-daemon-over-unix-socket.md).

## Consequences

- The laptop can be closed: cards keep running on the server.
- The double-take problem of two machines does not arise, because only one machine writes state.
- The owner sets the server up once by hand: squad, the repository clones, the Claude Code login (and
  `CLAUDE_CONFIG_DIR` for the workers, [config.md](../config.md)), `gh` and `glab` logins, project secrets,
  `squad setup`. The Claude Code login expires and is renewed from a device with a browser.
- What does not work remotely: opening a file, a worktree or a run folder in a local editor and a local diff (paths
  in the JSON are server paths; the result is read in the pull request); any argument that is a local path other than
  `--body-file`; long-running commands, which the allow-list refuses.
- Every remote call costs a network round trip and a new process on the server. The snapshot takes about 0.6 s on
  real state today. The read cache that exists (`CachedStore`) lives for one process, so it does not help across
  calls; a cache that does needs a long-lived process, which is ADR-0009's subject, not this record's.
- The owner's own general ssh key to the server is outside squad's control: an agent that can use it has a shell on
  the server. Keeping that key away from agents (a passphrase, a hardware key) is the owner's setup, and the docs name
  it.
- No new dependency: `ssh` and `ssh-keygen` are system tools, called from squad-adapters. squad-core is not touched.
- Tests hold the decision: a stub `ssh` on `PATH` that records its arguments and stdin (the request as the transport
  receives it); `remote-serve` cases for a missing or hostile header, a command off the allow-list, a removed device
  and an interactive login; `devices add` cases for a name or key that carries a quote, a comma, a space or a newline;
  and the agent refusal of `pair` and `devices`.
- The feature is off until `spec.remote.host` is set, so a machine without the key behaves exactly as today.

## Alternatives considered

- **squad-d on a TCP port with tokens.** A new network service, its own authentication and token storage, and a new
  attack surface, where ssh already gives encryption, key checks and revocation.
- **Two machines sharing state through git.** Slow, conflicts on every concurrent write, and `flock` does not hold
  across machines, so a card can start twice.
- **ssh only inside Flagship.** The terminal on the laptop would not reach the server, and a second client (a phone
  app, a script) would repeat the transport.
- **Pairing by a one-time code.** A code needs a channel to carry the new key to the server before the device is
  trusted: either an open network listener on the server, or the owner's existing ssh login, which makes the code
  redundant. Pasting one line on the server needs neither.
- **The owner's own ssh key for every device.** No per-device revocation, a full shell behind the key, and no way to
  tell the app from an agent.

## Open questions for the owner

- Where the server runs (a rented Linux host, a machine at home) and whether it is reached through a private network.
- Whether an agent on the laptop may forward calls at all (marked `agent: true`, as proposed), or the client refuses
  to forward for an agent caller.
