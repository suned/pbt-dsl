# 0068. Rebuild a test case without a command while shrinking

- **Status:** Proposed
- **Date:** 2026-12-01
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0029](0029-shrink-structured-values-by-zeroing-and-realigning-spans.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md),
  [0058](0058-search-the-model-for-a-path-to-each-rule.md),
  [0065](0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md),
  [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md); open question
  "Shrinking routed deliveries"

## Context

The goal is to spend less time shrinking without reaching larger cases. Every run of a candidate is a test
case against the services, so time is the number of runs. The shrinker (ADR 0008, 0029, 0065) edits the
choice sequence and stops when a round of its passes finds nothing or after 1,000 runs. On the loyalty
benchmark of `crates/pbt-dsl/tests/detection.rs` (six bugs, twenty seeds, in-memory fakes), nearly every
shrink spends its budget, and 49 of 117 end short of the known minimal case.

What was measured before this record, on that benchmark:

- **Where the runs go.** Of 97,000 runs, 65,000 are spent by four passes that give back 520 improvements
  between them: deleting a span and shifting the choices after it (24,000 runs, 353 accepted), moving
  choices after a deletion (18,600, 51), deleting blocks of choices (15,800, 96) and lowering two equal
  choices (6,400, 21). Deleting a span, zeroing it, lowering a choice and bisecting succeed in 13% to 49%
  of their runs.
- **Spending or saving runs on those passes does not help.** Running the cheap passes first before the
  others, as ADR 0065 tried, shrinks 57 seeds to their minimal case rather than 68. Dropping or narrowing
  the four passes, 65. A budget of 3,000 runs, 69.
- **Why the cases stall.** A probe deleted each command of every case that stalled and compared the
  commands after it with what they had been. With 3,000 runs, 33 of the 48 stalled cases are local minima.
  In every one, some command can be deleted only if the commands after it keep their meaning: deleting it
  alone makes the case pass because they become other commands. None is stuck because every remaining
  command is needed. Of 497 single deletions in stalled cases, 102 keep the later commands and so remove a
  command the failure needs; 218 turn a later command into another action although that action was still
  ready; 45 keep the action and change its arguments or what it delivers; 121 leave a later action not
  ready, because it took what the deleted command made, such as a delivery of a parcel of a deleted order.

The later commands change because a command's choices are read in order and mean something by position:
the number of routing choices at a step's start is the number of messages the dependencies hold (ADR
0047), a "send something owed?" or "take something waiting?" choice is drawn only when there is something
to send or take, and a `one of` argument or a delivery picks by position among what is there. Deleting a
command moves all of them. The passes of ADR 0029 and 0065 repair that by guessing a shift of one or two
choices, which is what their 65,000 runs do, and the probe shows the repair most stalls need is larger
than they try.

The interpreter can already turn a command back into choices: the search of the model (ADR 0058) replays
a path by steering, for each step, its action's index and the choices that draw its arguments, and for a
delivery the choices that make the dependency deliver what the step takes, found by simulating the
delivery with small candidate choices.

## Options considered

1. **More budget, or fewer runs on the four passes.** Measured above: at most one seed more or fewer, at
   three times the time or at the cost of three seeds.
2. **Encode choices so that a deletion does not move them.** Always draw the owed and waiting choices,
   and name what a delivery or routing picks by something stable rather than its position. Addresses the
   218 and some of the 45, not the 121, and changes how every state-dependent draw is encoded, with the
   open question on routed deliveries undecided on what a stable name would be.
3. **Rebuild the case without a command.** A pass deletes a command, or a run of them as `delete runs` of
   ADR 0065 does, and runs the test case again with the remaining commands steered to be the same
   commands: the same action with arguments drawing the same values, and for a delivery the same thing
   delivered the same way, with the choices that make them now. A command that cannot be made, because
   its action is no longer ready or no small choices deliver the same thing, is skipped, so a command that
   took what a deleted one made goes with it. What the run draws is a candidate like any other, accepted
   only if it fails the same way and is shortlex-smaller (ADR 0008). It costs one run per deletion.

## Decision

Option 3, as two passes: rebuilding without runs of commands, as `delete runs` of ADR 0065 makes them,
right after that pass, and rebuilding without each command right after `delete span` of ADR 0029. Each
goes after the deletion by choices that it repeats, so that a deletion by choices that happens to succeed
is still tried first. Tried before every other pass, rebuilding shrank `canvases`' `delete-keeps-pixels`
to four steps rather than three, the stall over a sum that ADR 0065 cured by deleting runs first; tried
right after `delete runs` only, it shrank `fulfilment`'s `content-dedup` to five steps rather than four,
because deleting a delivery by its choices happens to make the next delivery take both messages, which a
rebuilt delivery never does. The runtime knows nothing of commands' meaning: it asks the state machine to rebuild a case
without some of its outermost spans, and the interpreter steers the rebuilt case as it steers a path of
the model search, with these rules for making a command again:

- An action's argument draws the choices it drew before when they still draw the same value, else the
  smallest choices that do.
- A delivery takes the smallest choices that deliver the same thing, with the same departures and the
  same further deliveries in the step.
- What a command drew after its arguments, such as an imitation's departures, is drawn as before.
- The routing choices at a step's start, and the owed and waiting choices, take the simplest value, as a
  replayed path's do.
- A command that is a dependency sending what it owes, or a consumer taking what reached its queue, is
  not rebuilt; a case with one is skipped at that command.

The other passes, their order and the budget are unchanged, so that a rebuilt case that fails is shrunk
further by them.

### Measured

The loyalty benchmark, six bugs with twenty seeds each (seventeen for `expiry-from-now`, which three
seeds never find), before and with the pass. Runs are the shrinker's, summed over the 117 shrinks;
"budget" is how many shrinks spent all 1,000 runs.

| | Before | With the passes |
|---|---|---|
| Seeds at their minimal case | 68 of 117 | 85 of 117 |
| Shrinks that spent the budget | 62 | 44 |
| Runs | 96,353 | 92,285 |
| Time spent shrinking, summed | 1,374 s | 1,322 s |
| Mean per shrink | 11.7 s | 11.3 s |
| Longest shrink | 58 s | 71 s |

By bug, seeds at their minimal case: `parcels-over-ten` 19 to 20, `count-not-set` 9 to 9,
`award-per-delivery` 7 to 13, `refund-before-award` 11 to 16, `error-swallowed` 16 to 18,
`expiry-from-now` 6 to 9. Seed 0 of every bug, the seed the acceptance tests use, ends at a case as small
as before or smaller. Over all seeds, 34 end smaller and 6 larger, the six with the budget spent: a greedy
shrink that takes another path from the same start can end at a larger local minimum, and the shrinker's
order over choices lets a case grow in steps while its choices shrink.

Where the passes sit decides how much time they save. Before every other pass, 85 seeds reach their
minimal case, 35 spend the budget, and shrinking takes 88,424 runs and 1,177 s, 14% less than before; but
the two acceptance tests named above get larger. Right after `delete runs` only, 84 and 42, 90,491 runs
and 1,242 s, and `content-dedup` gets larger. Where they are, both tests hold and the saving in time is
4%. Most of the time still goes to the four passes that guess a shift after a deletion: 60,000 runs for
331 improvements, where the two rebuilding passes take 2,434 runs for 151. Dropping or narrowing those
four was measured before this record and reached larger cases; with rebuilding in place that may no
longer hold, and is the next thing to measure.

Two things the passes found that the benchmark's known minimal cases did not: `refund-before-award`
fails with five steps, without an enrolment or an award, as the fake answers a revoke of an order never
awarded for a customer never enrolled with success, and `count-not-set` with three; the known cases have
eight and four.

A run of a rebuilding pass costs more than a run of another, 22 ms against 18, from simulating a delivery
with candidate choices until one delivers the same thing.

The kv/accounts benchmark, nine bugs with 100 seeds each: every seed reaches its minimal case, as before,
with fewer median runs for six bugs (`stale-overwrite` 336 to 303, `reused-id` 101 to 89,
`zero-deposit` 39 to 30, `thousands` 115 to 99) and more for three (`self-transfer` 75 to 81,
`delete-noop` 184 to 186, `empty-value-crash` 9 to 10).

## Consequences

- A deletion no longer depends on the choices after it keeping their meaning by chance, and a command that
  only exists to hold a later command's choices in place can go.
- The state machine must be able to make a command again from the command itself. The interpreter does;
  a machine that cannot answers that it cannot, and the pass does nothing for it.
- A rebuilt case's choices before each action are the simplest ones, so a failure that needs a routing
  departure or an owed message sent at a particular step is not found by this pass; the other passes still
  apply to the case as it is.
- The open question on shrinking routed deliveries is to be revisited with the measurement.
