# 2026-12-05-brain-5

## requirement
A low-risk squad card gets one review pass (adversarial-review); /code-review runs only at medium or high risk.
Body: runs/2026-12-05-brain-5/REQUEST.md (the card body, verbatim).
queue-card: squad-one-review-low-risk-2

## done_condition
Today every squad card gets two reviews, /code-review at high effort and adversarial-review, 0.29 to 0.30M weighted tokens per case, and both read the same files again. After this card a low-risk card gets adversarial-review only, the review bin/verdict-json needs; medium and high keep both. These pass: (count first, CLAUDE.md rule 8) STATE.md `## assumptions` names how many squad cards in the last 30 days were risk low and how many findings /code-review raised on them that adversarial-review did not also raise; if that second number is above 0, the worker stops (`squad end brain squad-one-review-low-risk-2 block <the count>`) and ships nothing. (one review) a bin/test-drain or bin/test-run-task fixture case shows a risk-low card's worker brief names one reviewer (adversarial-review) and a risk-medium and a risk-high card's brief names two; bin/evidence's `review` gate still fails a diff with no REVIEW.md (an existing or new bin/test-evidence case). (jail assertion) the "worker runs jailed" case in bin/test-drain (the `check "RED  the worker runs jailed, ...` line, its assertion and the brain_SANDBOX branch around it) is byte-identical to origin/main; `git diff origin/main -- bin/test-drain` shows no changed or removed line in that block. bin/test-drain, bin/test-run-task, bin/test-evidence green; bin/test-all --pr origin/main green.

scope: LOCAL

## assumptions
- Count (rule 8): 99 squad cards in the last 30 days had a low-risk run (120 runs of 283 squad-card runs).
- On those runs, /code-review raised at least 5 real findings that adversarial-review did not also raise.
- Detail and method: reports/2026-12-05-one-review-low-risk-count.md.
- The count is above 0, so the done_condition says stop: `squad end brain squad-one-review-low-risk-2 block 5`.
- No edit, no worktree, no ship-intent.json: the stop comes before step 4 (the check).
- `bin/new-run --request` found no saved owner turn; REQUEST.md is the card body copied byte for byte.

## approach
Stop before any edit: the count gate in the done_condition fails.

## why
Low-risk cards keep two reviews.
On low-risk squad cards, /code-review caught 5 real bugs that adversarial-review passed.
Dropping /code-review there would have shipped them; the owner decides the next step.

## risk
low: no code changed.

## state
blocked: count gate, 5 findings above 0.

blocked: true
reason: the count gate fired (5 /code-review findings adversarial-review missed on low-risk squad runs, above 0); the done_condition says stop and ship nothing, so no edit, no bin/evidence, no verdict. Card ended: squad end brain squad-one-review-low-risk-2 block 5.
