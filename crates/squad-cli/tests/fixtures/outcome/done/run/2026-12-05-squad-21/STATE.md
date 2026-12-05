# STATE: 2026-12-05-squad-21

## worktree
../.wt/squad/2026-12-05-squad-21

## requirement
The watch closes a card that a merged -N card replaced, and asks the owner restart or cancel for each orphan and dead wait.
queue-card: squad-board-hygiene

## scope
scope: LOCAL (the watch pass in squad-core: its forge merge step and one daily step before it saves watch.json)

## approach
Align: after `forge_end` marks a card `<k>-N` done from a forge merge, `supersede` cancels `<k>` and older `<k>-M` of the same project, through the fence and an `outcome` event by actor `squad`, as the owner's `end cancel` does. A daily `ask_dead` step (stamp `_asked` in watch.json) reuses `orphans()` and `after_record()` to post one `decision@1` per orphan and per dead wait, skipping an id whose last question is unanswered.

## why
Watch closes replaced cards, asks about orphans
Today the owner closes replaced cards by hand, and no one asks about an orphaned card or the cards that wait on it.
Now the watch closes a card when its -N replacement merges, and asks the owner once a day to restart or cancel each orphan and dead wait.

## done_condition
Today a card that a newer -N card replaced stays failed or unmet on the board until the owner closes it by hand, and an orphaned card and the cards that wait on it sit there with no question to the owner. After this change the watch closes replaced cards when the replacement merges, and asks the owner restart or cancel once a day for each orphan and dead wait. These pass: cargo test --workspace, with a fixture per case: (1) when card <k>-N merges in the forge, the watch pass closes <k> and every <k>-M (M < N) whose status is failed, unmet, stopped or waiting, as cancelled with reason "superseded: <k>-N, <PR link>" and actor "squad"; (2) a replaced card that is running, or has an open PR, is not closed; (3) a card <k>-N that merges with no original or siblings closes nothing; (4) a card named like <k>-2 whose base key <k> belongs to another project is not touched; (5) once a day, for each card that is orphaned (card file, no worker record) and for each card whose after: names an orphaned, failed or cancelled card, the watch posts one decision@1 to the owner with actions [restart, cancel]; it posts it again only after that decision is answered and the state comes back; (6) the watch never restarts or cancels such a card itself; the owner's answer does it; (7) fixture: squad-needs-you-feed orphaned, with squad-chief-rules, squad-chief-dispatcher and squad-owner-answer-routing waiting on it: one question for the orphan, one for each dead wait, no action taken. docs/engine.md states both rules. CI green.. Evidence: cmd cargo test --workspace. Not verified: none.

## check
command: cargo test -p squad-cli --test board_hygiene
files: crates/squad-cli/tests/board_hygiene.rs

## assumptions
- origin was unreachable for bin/new-run; the worktree is on the last fetched origin/main 6668868.
- "waiting" for a replaced card means a card file with no worker record (the board's `waiting` or `orphaned` row); both are closed, since neither will ever start once the replacement merged.
- A replaced card with a merge request whose state this pass did not read counts as open and stays: the watch reads the forge once per pass (Forge budget) and sends no extra request.
- The supersede step runs only on the forge merge path (`forge_end`), not on the owner's `end complete`: the card names "merges in the forge", and the owner's end command is out of scope.
- A card that is both orphaned and a dead wait gets the dead-wait question only, so case 7 gives four questions, not seven.
- "orphaned" for a dead wait's target means the board's `orphaned` row (no record and nothing left to wait for); a target that itself legitimately waits on a running card is not orphaned, so its waiters are not asked.
- Dead-wait targets are `failed` and `cancelled` records, as the card says; `unmet`, `stalled` and `needs_owner` are not.
- Question ids are `<p>:orphan-<key>` and `<p>:after-<key>`, posted in the card's own thread by actor `squad`.
- "Answered" means a `decisions.jsonl` row with that id at or after the question, or a `decision` event with that id in the thread.
- Re-judge 2026-12-05: the card's write scope now holds owner.rs, so this run routes the answer: `squad decide <p>:orphan-<key>|<p>:after-<key> restart|cancel`.
- `restart` queues the card named in the question (hold `owner`); for a dead wait its `after:` still holds it, and the dead target is not restarted.
- The answer takes only an open question on a card with no record or a `queued` one; any other state is refused as "the question no longer holds".
- The new tests live in crates/squad-cli/tests/board_answer.rs, not in the locked check file board_hygiene.rs: a change to the locked check needs the owner's approval (gate:check).
- An agent session gets the same refusal as for any owner item (`agent_refusal`).
- The daily stamp `_asked` goes into watch.json only on a pass that posted a question: the recorded contract replay fixes watch.json bytes, and contract fixtures are never edited in squad.
- Tests live in squad-cli/tests: squad-core has no dev-dependencies and its Cargo.toml is outside the write scope.

## done
- red check, a fixture per case: crates/squad-cli/tests/board_hygiene.rs
- supersede on a forge merge: crates/squad-core/src/cmds.rs `supersede`
- daily orphan and dead-wait questions: crates/squad-core/src/status.rs `ask_dead`, crates/squad-core/src/cmds.rs `watch_answered`
- both rules documented: docs/engine.md
- the owner's restart or cancel answer: crates/squad-core/src/owner.rs `decide_dead`, crates/squad-core/src/cmds.rs `answer_dead`; test crates/squad-cli/tests/board_answer.rs `the_owner_answer_restarts_or_cancels_the_card`
- supersede runs before forge_end's done record, so a pass that stops between them retries both: crates/squad-core/src/cmds.rs `watch_answered`; test `a_merge_whose_pass_stopped_before_its_done_record_closes_the_rest_on_the_next_pass`


## risk
medium: the watch now cancels cards and posts questions to the owner on its own; a revert undoes it.

## behaviour
When a replacement card merges, the board drops the older failed, unmet, stopped or never-started cards it replaced, each with a "superseded" reason. Once a day the owner gets one restart-or-cancel question for each orphaned card and each card stuck behind a dead one. The owner answers it with `squad decide <id> restart` or `cancel`.

## state
Worker records of replaced cards become cancelled (a record is made for a card that had none); card threads get an outcome or a question event; the watch file keeps a daily stamp after a pass that asked.

## title
feat(watch): close superseded cards and ask about orphans and dead waits


## diagram
```mermaid
flowchart TD
  forge[(forge: merge request state)] --> watch["cmds.rs watch_answered (watch pass)"]
  watch -->|"k-N merged"| sup["cmds.rs supersede"]
  sup -->|"cancel k, k-M (M < N): failed, unmet, stopped, waiting"| rec[("p/workers/*.json + thread outcome event, actor squad")]
  sup --> fend["cmds.rs forge_end: done record of k-N (unchanged)"]
  watch -->|"once a day, before watch.json is saved"| ask["status.rs ask_dead"]
  ask --> dead["status.rs dead_after + orphans()"]
  ask --> una["status.rs unanswered"]
  ask -->|"decision@1, actions restart / cancel"| thread[("card thread: question to the owner")]
  owner([owner: squad decide id restart or cancel]) --> dd["owner.rs decide / dead_card / decide_dead"]
  dd --> una
  dd --> ans["cmds.rs answer_dead"]
  ans -->|"restart: back_to_queue, hold owner"| rec
  ans -->|"cancel: record cancelled + outcome event"| rec
  dd -->|"row + decision event"| log[("decisions.jsonl + card thread")]
  log -. "answered: ask again only if the state comes back" .-> una
  tests["tests: board_hygiene.rs (locked check, cases 1-7), board_answer.rs (answer route, retry after a stop)"] -.-> watch
  tests -.-> dd
  docs["docs/engine.md: Board hygiene rules"] -.-> watch
```
