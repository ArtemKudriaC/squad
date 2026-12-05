## worktree
../.wt/brain/2026-12-05-brain-6

## requirement
Owner, 2026-12-05: remove what is left of the Python squad (answer (a)). Delete the 40 dead fixtures, point live docs
at the squad binary's own format docs, drop the leftover script names from repos/squad/squad.md and .gitignore.
Cards, events, reports, queue, metrics and run patches stay as history.
queue-card: brain-python-squad-leftovers

scope: LOCAL (docs and one fixture folder, no code path reads them)

## approach
Align: delete tests/squad-contract/, replace each live citation of the retired contract with the squad repo's
docs/engine.md, name the squad binary instead of the deleted script, and drop the .gitignore block for the old
.claude/foreman runtime folder, because nothing writes that folder any more.

## why
Python squad leftovers removed
Readers of brain docs were sent to deleted scripts and a retired format, and dead fixtures sat in the tests folder.
Now the docs point at the squad binary and its own format docs, and the dead fixtures are gone.

## done_condition
Today brain still holds 40 fixtures of the deleted Python squad and live docs that point readers at deleted scripts or a retired contract. After this change the docs point at the squad binary's own format docs, and the dead fixtures are gone. These pass: (1) tests/squad-contract/ is gone (40 JSON fixtures recorded from the deleted Python squad; nothing reads them); (2) `git grep -nE 'bin/squad\b|bin/squad-|squad_fence|squad-contract-record|squad-report|test-squad|tests/squad-contract' -- bin .claude/skills .claude/hooks .claude/rules CLAUDE.md docs repos .gitignore tests` finds only docs/squad-contract.md and docs/CHANGELOG.md entries dated before 2026-12-05; (3) docs/squad-contract.md keeps its "Retired on 2026-12-05 ... History only below" line and is not deleted; every live doc that cites it as the format (docs/agent-cockpit-plan.md, docs/bots.md, docs/squad-cockpit-compat.md, docs/squad-plan.md, repos/squad/squad.md) names instead the squad binary's own source of the format (the squad repo's docs/schemas or docs/engine.md, whichever holds that call), or says the line is history; (4) repos/squad/squad.md:67 no longer names bin/test-squad-contract; (5) .gitignore:59 no longer names bin/squad-migrate (the rule it comments stays if a path still needs it, else it goes); (6) bin/test-all --pr origin/main green.. Evidence: cmd bin/test-all --pr origin/main. Not verified: none.

## check
command: test ! -e tests/squad-contract && grep -q 'Retired on 2026-12-05.*History only below' docs/squad-contract.md && ! git grep -nE 'bin/squad\b|bin/squad-|squad_fence|squad-contract-record|squad-report|test-squad|tests/squad-contract' -- bin .claude/skills .claude/hooks .claude/rules CLAUDE.md docs repos .gitignore tests ':!docs/squad-contract.md' ':!docs/CHANGELOG.md' && ! git grep -n 'squad-contract' -- docs/agent-cockpit-plan.md docs/bots.md docs/squad-cockpit-compat.md docs/squad-plan.md repos/squad/squad.md && ! grep -nE 'squad-migrate|^\.claude/foreman/' .gitignore && ! git grep -n 'bin/squad' -- docs/squad-plan.md repos/squad/squad.md

## assumptions
- The CHANGELOG 2026-11-23 entry (line 40, bin/squad-migrate) is dated before 2026-12-05, so it stays as history; the done_condition allows it.
- The .gitignore block for .claude/foreman/ goes: no such folder exists and no script writes it (bin/owner_turns.py only maps old record paths).
- The squad repo's code holds the format of the calls Cockpit and bots read: crates/squad-cli/src/api.rs (queue, decide, propose) and crates/squad-core/src/status.rs (status --json). engine.md only names them, so the live docs cite the code.
- A PCRE grep (\b honoured) also hits repos/agent-cockpit/{bin/drive,features.md,verify.md}, repos/bodr-ios/bodr-ios.md and docs/plan-learnings-diet.md; they are outside this card's write area, so this run leaves them. The literal done_condition grep does not hit them.
- gate:tests flags the 39 deleted fixtures; the run leaves its approval to the owner, since no run may approve a gate.
- squad-plan.md names `bin/squad <cmd>` throughout; the run renames each to `squad <cmd>` per the 2026-12-05 CHANGELOG table, since the script is gone.

## done
- dead Python squad fixtures deleted: tests/squad-contract/
- old foreman runtime ignore block dropped, squad runtime comment names the binary: .gitignore
- squad plan names the binary and points at the squad repo's docs/engine.md: docs/squad-plan.md
- pin section replaced by how brain finds the binary: repos/squad/squad.md
- contract citations point at the squad code that defines each call: docs/agent-cockpit-plan.md, docs/bots.md, docs/squad-cockpit-compat.md

## risk
low: docs, an ignore block for a folder that no longer exists, and fixtures nothing reads

## behaviour
A reader of the squad docs now finds the squad binary and the squad repo's engine notes, not deleted scripts or the
retired contract. The dead recorded fixtures of the old squad are gone from the tests folder.

## state
Verdict all-met-with-unverified (gate:tests waits for the owner); ship-intent.json written for bin/drain.

## title
docs(squad): remove what is left of the Python squad

## diagram
```mermaid
flowchart LR
  F["tests/squad-contract/ (39 fixtures)"] -->|deleted: nothing reads them| X((gone))
  G[".gitignore"] -->|drops .claude/foreman block, comment names the binary| B["squad binary"]
  P["docs/squad-plan.md"] -->|bin/squad cmd becomes squad cmd| B
  S["repos/squad/squad.md"] -->|pin section becomes how brain finds the binary| B
  A["docs/agent-cockpit-plan.md"] --> C
  O["docs/bots.md"] --> C
  K["docs/squad-cockpit-compat.md"] --> C
  C["squad repo code: crates/squad-cli/src/api.rs, crates/squad-core/src/status.rs"] -->|defines the calls of| B
  R["docs/squad-contract.md (retired, history)"] -.->|no longer cited as the format| C
```
