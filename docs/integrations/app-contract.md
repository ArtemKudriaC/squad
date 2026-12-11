# Integration: a desktop app

A desktop app reads squad's state and acts on it only through the `squad` CLI. It never writes squad's files: squad
guards them with `flock` and atomic renames ([ADR-0008](../adr/0008-state-is-files-with-flock.md)), and a second
writer would race the engine. The app may watch files for live changes; this file names which.

This file is the only contract an app is built against. A change to a command listed here updates this file in the
same pull request.

## Discover the commands

`squad commands --json` prints a JSON list. Each entry is
`{"name": str, "description": str, "argument_hint": str, "source": str}`. `source` is `project` or `user` for a
slash command from a skill or command folder, and `squad` for squad's own commands an app may call, in the order of
`crates/squad-cli/src/catalog.rs`.
