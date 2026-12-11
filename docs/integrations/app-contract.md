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

## `squad now`

The lead's one-line "what I do right now" status.

```
squad now <project> [<text>...]
```

- `<project>`: an existing project name. `<text>`: the rest of the arguments, joined with one space.
- The text is trimmed, every run of whitespace (newlines and tabs too) becomes one space, and it is cut at 200
  characters. An empty text (or none) clears the line.
- Output (always JSON, one line): the stored line `{"text": "<string>", "at": "<UTC ISO time>"}`, or `null` after a clear.
- Exit codes: 0 done; 1 unknown or invalid project, or a write failed; 2 no project given.
- Write: `<project>/now.json`, replaced atomically under the file's lock; a clear deletes the file.
- Leads call it themselves after each step (the lead prompts and the generated SQUAD.md say so). Squad stops
  the line when the lead stops or falls asleep: `squad stop` and the sleep delete `now.json`.

Where it shows in `squad status --json`:

```json
{ "lead": { "session": "...", "now": { "text": "reviewing card w1", "at": "2026-12-03T12:00:00Z" } } }
```

- `squad status <project> --json`: `lead.now`, present only while the project has a lead and a line exists.
- `squad status --json`: `leads[].now`, present only while a line exists.
- No line means no `now` key (read it as null). All other fields are unchanged.

Live change: watch `<project>/now.json` (JSON object `{"text","at"}`; the file is absent when none).

## Update squad

`squad update [--check] [--json] [--source <git url>]` compares the installed commit (cargo's record in
`$CARGO_HOME/.crates2.json`) with the newest commit of the source and, unless `--check`, rebuilds with
`cargo install --git <source> --locked --force squad-cli` when they differ. cargo's output goes to stderr. `--json`
prints one object:

```json
{"source": "git@github.com:OWNER/squad.git", "installed": "<sha or null>", "latest": "<sha>", "current": true, "updated": true}
```

`installed` is null when squad was not installed from git. `current` says the binary on disk is now the newest.
Exit 0 on success, 1 when no source answers or the build fails, 2 on a bad flag.
