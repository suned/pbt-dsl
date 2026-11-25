# 0057. Build on test cases that reached a rule first

- **Status:** Accepted
- **Date:** 2026-11-25
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [0018](0018-favour-boundary-values-when-generating-integers.md),
  [0028](0028-generate-structured-and-invalid-input.md), [0056](0056-report-which-rules-a-run-reached.md);
  open question "Weights and asked-for boundary values"

## Context

A specification of a real system describes a journey of about ten dependent steps: two people register and
sign in, one shares a link, the other signs up through it, the signup is delivered and a referral recorded,
a buy fills and is delivered, and the referral is paid. Beside it are the actions that keep the journey
honest: signups without a link, with a link that does not exist, from other countries, KYC approvals that
pay nothing. Thirteen actions in all.

What a run reached ([ADR 0056](0056-report-which-rules-a-run-reached.md)) shows that 200 test cases of it
never record a referral, so every rule after that is untested, though the run passes. Two things stand in
the way.

1. **A hidden weight.** An action is drawn among all actions, and one that is not ready, because an
   argument cannot be drawn yet, gives way to the next one in the order the specification declares them
   (ADR 0015). That keeps a choice meaning the same action whatever the state, which shrinking needs. But
   while nothing has been shared, the turns of the two signups through a link pass to the next action,
   the signup without one: it was applied in 149 test cases, the signup through a link in 4.
2. **Depth.** The journey needs its steps in order, in one test case of about ten steps on average among
   thirteen actions, and later steps pick among everything earlier ones made: a delivery picks one of all
   the signups so far, most of them not through a link.

Each idea was measured on that specification, with one seed and 200 test cases, by what ADR 0056
reports. In the number of test cases that applied each:

| | Shared a link | Signed up through it | Recorded a referral | Paid it |
|---|---|---|---|---|
| Today | 12 | 4 | 0 | 0 |
| A, drawing among the ready actions | 18 | 7 | 1 | 0 |
| A, with swarm testing (half the actions in each test case) | 3 | 0 | 0 | 0 |
| A, with weights: 1 on the five side actions, 4 on the rest | 33 | 11 | 1 | 0 |
| A, with building on test cases (B below) | 40 | 16 | 0 | 0 |
| A, up to 40 steps | 21 | 10 | 1 | 0 |
| A and B, up to 40 steps | 55 | 26 | 8 | 5 |

Swarm testing loses for the reason ADR 0018 found with fewer actions: a journey needs most of the actions
in one test case. Weights help each step a little, and the product of little helps is still nothing at the
end. Building on test cases is the only one that reaches the payout, and only when a test case has room to
go on.

That a choice sequence can be replayed is what makes B possible (ADR 0008): a test case is its choices, so
a later one can start with an earlier one's and go on from where it ended. It is also what keeps A from
touching shrinking: a choice is recorded as the action it chose, and replaying it reads the record back,
whatever made the generator pick it.

### Measured with the implementation

With 1b, 2d and 3b implemented, at the usual limit of 20 steps, on the referral specification (seed 7, 200
test cases), and with only 2d and 3b, drawing as today:

| | Signed up through a link | Recorded a referral | Paid it | Found it paid already |
|---|---|---|---|---|
| 2d and 3b, drawing as today | 28 | 0 | 0 | 0 |
| 1b, 2d and 3b | 44 | 8 | 3 | 2 |

Building on test cases needs the fairer draw there: with today's, the turns of the signups through a link
still go to the signup without one, and what is kept is mostly signups that lead nowhere.

On the corpus, `crates/pbt-dsl/tests/detection.rs` (100 seeds of `kv-store` and `accounts`) finds every bug
as before, with medians within noise (the slowest, `exact-withdraw`, 73 test cases before and 83 after;
`self-transfer` 60 and 41), every bug shrunk to its minimal case, and somewhat more shrink attempts. The
acceptance tests changed in three places, and two tests of the interpreter in one:

- `rooms`' `double-delivery`, rare to begin with, is found less often. Over seeds 0 to 5, within 500 test
  cases: 4 of 6 today, 1 of 6 with 1b alone, 5 of 6 with 2d alone, 2 of 6 with both; seed 0 did not find
  it in 3000. It needs a viewer to subscribe twice to their own room, which no rule tells apart from
  subscribing once, so building on test cases does not lead to it. Its minimal case
  starts with `create_room`, which today's draw favours: `unsubscribe`, declared last, is not ready until
  someone subscribes, and its turns go round to the first action. 1b takes that away; 2d alone helps.
- `fulfilment`'s `cancel-before-place` is found sooner, after 17 test cases, as the shipment a cancelled
  order's placement sends (`effect`) rather than as the order's status read later (`response`), which
  the manifest records.
- `shop`'s `exact-balance-declined` stops shrinking at a price and balance of 2 rather than 1, the stall the
  open question "Shrinking a threshold over a sum" describes for this bug.
- The two tests of the interpreter shrink to other cases of the same size.

So the two parts pull apart on the corpus: building on test cases costs nothing there, and the fairer draw
costs `rooms` a bug that an accident of declaration order was finding. On the referral specification each
needs the other.

## Options considered

1. **The hidden weight.**
   - (a) As today.
   - (b) **Draw among the ready actions only, when generating.** A choice is still recorded as the
     action's index, so it means the same action when it is replayed or shrunk; a replayed choice of an
     action that is not ready still gives way to the next, as today.
2. **Reaching deep journeys.**
   - (a) Weights on actions, written in the specification. Measured: not enough alone. They also ask the
     author to know which actions are rare, which is what the report of ADR 0056 is for finding out.
   - (b) Swarm testing. Measured: worse.
   - (c) Longer test cases alone. Measured: not enough alone.
   - (d) **Build on test cases that reached a rule first.** When a test case applies a rule that no earlier
     test case of the run applied (ADR 0056's count goes from 0 to 1), its choices are kept. Later test
     cases sometimes start by replaying one of them, without the choice that ended it, and go on at
     random. No syntax: the specification says which rules there are, and the run favours what reached
     new ones. Coverage-guided fuzzers work this way.
   - (e) A journey written in the specification, as a sequence the framework must reach. An example-based
     test inside a property-based one, and one more thing to keep in step with the actions.
3. **How long a test case that builds on another may be.**
   - (a) Within the same limit as any, `--max-steps`. A test case kept for reaching something new is often
     near the limit already, and then has no room to go on: with 20 steps, building on test cases recorded
     no referral.
   - (b) **The limit counts only the steps after what it replays**, so that test cases can build on each
     other step by step. A failure found this way is longer before shrinking, which shortens it as any.
     Not measured as such: the prototype raised the limit to 40 instead, which is the nearest it came.

## Decision

1b, 2d and 3b, with the cost to `rooms` above accepted: the order actions are declared in was finding
that bug by accident, and the same accident can as well hide another. Weights in the specification stay
open; the run's own counts decide first.

### Rules

- **An action is drawn among those that are ready.** The choice is the action's index, as before.
- **A test case that applies a rule first**, one that no earlier test case of the run applied, of the
  specification or of a dependency imitated from its specification, is kept: its choices, without the
  last if it is the one that ended it.
- **Half of the test cases after the first one kept build on one**, picked uniformly from those kept: they
  replay its choices, then draw at random. Its steps do not count towards `--max-steps`.
- **Shrinking, replays and the report are unchanged.** A failing test case is its whole choice sequence,
  what it replayed included, and shrinking shortens it like any other.
- **A seed still decides the run**, as far as the services answer the same way: which test cases are kept
  depends on what they applied.

## Consequences

- A journey of many steps is reached by steps, each test case adding to one that got further than any
  before. The referral specification recorded and paid referrals for the first time without weights or
  copies broken on purpose.
- The order actions are declared in no longer weighs on how often they are drawn.
- A run spends half its test cases going on from earlier ones rather than starting afresh. On the corpus
  that cost nothing measurable (above).
- With 1b, `rooms`' `double-delivery` is found on fewer seeds, and its acceptance test runs from seed 1,
  which finds it within 500 test cases. `fulfilment`'s `cancel-before-place` is checked as found, an
  `effect`, while its manifest keeps the minimal case's `response`. `shop`'s `exact-balance-declined` is
  checked without comparing its size with the minimal case, as the open question on shrinking a threshold
  over a sum explains.
- Failures found by building on test cases are longer before shrinking, and shrinking takes longer.
- The rest of the journey, reading the grant after it was paid, was still not reached in that run, and a
  delivery still picks uniformly among everything sent. Whether picks should favour what was made last,
  and whether weights are still needed, are left to the open question on weights, judged by ADR 0056's
  report.
