# 0065. Delete runs of commands and shifted picks while shrinking

- **Status:** Proposed
- **Date:** 2026-11-29
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0024](0024-lower-a-choice-by-binary-search-while-shrinking.md),
  [0029](0029-shrink-structured-values-by-zeroing-and-realigning-spans.md),
  [0057](0057-build-on-test-cases-that-reached-a-rule-first.md),
  [0058](0058-search-the-model-for-a-path-to-each-rule.md); open questions "Shrinking routed deliveries",
  "Shrinking a threshold over a sum"

## Context

The shrinker (ADR 0008, 0024, 0029) makes every edit of a fixed list of passes in turn, on the smallest
failing case so far, goes on from the edit that last succeeded, and stops when a whole round of the list
finds nothing, or after 1,000 runs. A run of a stateful test case is a whole test case against the
services, about two seconds for a real system's referral specification, so the budget bounds how long a
failure takes to report.

Since ADR 0057 and 0058, failures often start from test cases that replay others or a path found in the
model. They are longer, and start with steps the failure does not need. Four of the corpus's acceptance
tests stopped short of their minimal case with the search of ADR 0058:

- `referrals`' `poison-hangs` at four steps where two suffice: deleting the first two leaves a delivery
  picking, by its position, a message no longer there, and no pass deletes a step and changes a later
  choice at once.
- `projects`' `assignee-email-leak` at three where two suffice: the path the search found kept a step
  that only supplied an earlier value to a later one. ADR 0058's shortening now keeps a later step's
  values when it deletes one, which removes such steps from the paths; no change to the shrinker.
- `fulfilment`'s `content-dedup` at five or six where four suffice, its two placements delivered one at a
  time rather than in one batch, its budget spent.
- `loyalty`'s `expiry-from-now`, in a VM, at eleven or twelve where seven suffice, its budget spent, from a
  case of about 190 choices.

How often each pass succeeds, over the 900 shrinks of `crates/pbt-dsl/tests/detection.rs` (100 seeds of the
nine bugs of `kv-store` and `accounts`), with the two passes of this record:

| Pass | Runs | Successes | Of its runs |
|---|---|---|---|
| Delete runs of consecutive commands (new) | 2,525 | 897 | 36% |
| Delete a span | 14,049 | 1,708 | 12% |
| Zero a span (ADR 0029) | 6,071 | 1,304 | 21% |
| Delete a span and realign what follows (ADR 0029) | 30,199 | 781 | 3% |
| Delete a span and give a later span its choices | 12,882 | 111 | 1% |
| Delete a span and lower the next pick by one (new) | 7,898 | 108 | 1% |
| Delete blocks of 8, 4, 2 and 1 choices | 21,866 | 73 | 0.3% |
| Lower one choice (ADR 0024) | 7,613 | 1,275 | 17% |
| Lower two equal choices together | 3,183 | 19 | 0.6% |

## Options considered

1. **Delete runs of consecutive commands**, as the first pass: half of the outermost spans, then quarters,
   down to pairs, so that a long case loses most of what it does not need in a few runs.
2. **Delete a span and lower by one the first choice of one of the next four spans**, for a pick by
   position, such as a message to deliver, that the deletion shifts.
3. **Two tiers of passes.** The four that succeed most for their cost (deleting runs of commands, deleting
   a span, zeroing a span, lowering a choice) run until a round of them finds nothing; only then the
   others. Measured: it halves the runs of shrinking on `detection.rs`, but shrinks three tests of the
   interpreter to larger cases (`sessions`' extended read to four steps instead of three, and `canvases`'
   backtracking name and slow fill each one step longer): values lowered before the costly deletions
   have their turn leave steps that can no longer be deleted. With only the deletions and zeroing in the
   first tier, and the others going on from where they stopped, every case is as small as before, and the
   runs are as many as before.
4. **Delete a span and raise by one a later choice**, so that a delivery of one message may take two once
   the step that delivered the other is deleted. Measured: it shrank nothing further.
5. **A larger budget.** `content-dedup` reaches its minimal case in 1,606 runs, but every run is a test
   case: on the referral specification, 1,000 more runs is half an hour more.

## Decision

Options 1 and 2, as passes before and after the other deletions of ADR 0029. The order of the passes and
the budget are unchanged.

Measured with both, against the shrinker before this record and with the search of ADR 0058:

- `detection.rs` shrinks every bug to its minimal case with every seed, as before, in about as many runs
  (`delete-noop` 169 then 184, `stale-overwrite` 303 then 336, `exact-withdraw` 94 then 85, `thousands` 89
  then 115).
- `poison-hangs` is shrunk to its minimal case, in 205 runs rather than stopping at 362.
- `content-dedup` reaches four steps, both placements delivered in one batch, but spends its budget with
  quantities of 2 and a stock of 8 where 1 and 2 suffice. It is checked as caught without comparing its
  size.
- `expiry-from-now` still spends its budget at eleven steps, and is checked the same way.
- `loyalty`'s `parcels-over-ten`, found from another test case since ADR 0058's shortening keeps values,
  stops at a list of twelve parcels where eleven suffice. Its length was drawn as a boundary value, and
  ADR 0018 orders the boundaries of 1 to 12 as 1, 12, 2, 11: shrinking lowers which boundary it is, so
  from 12 it reaches 1 or 2, which pass, never 11. Ordered by size, 1, 2, 11, 12, it reaches eleven
  parcels, but the bug is then found first from yet another test case, which keeps an extra step and
  spends its budget; that order is left for a later record. It is checked as caught without comparing its
  size.
- `canvases`' `delete-keeps-pixels`, against the fake in `interpret_canvases.rs`, is shrunk to its three
  steps rather than four: deleting runs of commands removes the extra canvas before the others are lowered,
  the stall the open question on a threshold over a sum described.

## Consequences

- A long case, as building on test cases and replaying paths make, loses what it does not need in fewer
  runs, and a delivery no longer keeps a step alive only because it picks by position.
- The three cases still short of their minimal case are in the open questions on shrinking routed
  deliveries and a threshold over a sum. Most of a round's runs go to passes that rarely succeed, as the table shows; how
  to spend fewer runs on them without reaching larger cases is open.
