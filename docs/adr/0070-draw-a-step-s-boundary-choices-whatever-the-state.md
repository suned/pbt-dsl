# 0070. Draw a step's boundary choices whatever the state

- **Status:** Proposed
- **Date:** 2026-12-02
- **Deciders:** project owner
- **Related:** [0015](0015-syntax-of-the-dsl-version-2.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [0057](0057-build-on-test-cases-that-reached-a-rule-first.md),
  [0061](0061-imitate-a-service-from-its-real-specification.md),
  [0068](0068-rebuild-a-test-case-without-a-command-while-shrinking.md); open question "Shrinking routed
  deliveries"

## Context

A step of a stateful test case reads its choices in order: whether to send something a dependency owes
and which (ADR 0052), the routing choices for what the dependencies hold (ADR 0047), whether to take
something waiting at an imitated consumer and which (ADR 0061), then the action's index and its arguments.
The action's index is already drawn over every action, with one that is not ready giving way to the next
that is, so that a choice means the same action whatever the state (ADR 0057), and a `random` definition
draws its choice of alternative even when the alternative cannot produce a value yet, for the same reason.
The owed and waiting choices are not: each is drawn only when there is something owed or waiting. Delete
a step that left something owed, and the step after it reads its action's index from the choice that was
the owed bit.

The probe behind ADR 0068 counted, over 497 single-step deletions in stalled loyalty shrinks, 218 that
turned the next step into another action although its action was still ready, and 336 of 395 divergences
began at the step right after the deleted one. Rebuilding (ADR 0068) repairs that by meaning at one run
per deletion, but a plain deletion that keeps the later steps' meaning costs less than a rebuilt one, 18
ms against 22, and is what every other pass makes. Hypothesis, read for ADR 0069, keeps its stateful
draws stable the same way: a rule's index is drawn over the unfiltered rule list and a bundle reference
counts from the newest element, with the comment that it "makes it easier to delete data generated
earlier".

## Options considered

1. **Leave the two bits conditional.** A step with nothing owed or waiting reads two choices fewer; a
   deletion that changes whether something is owed moves every later choice.
2. **Draw both bits always.** A step reads the same choices at its start whatever the state; a bit drawn
   1 with nothing owed or waiting does nothing. Two choices more per step; nothing else changes, since the
   choices a plan or a rebuilt case steers come after these.
3. **Also count what a pick refers to from the newest.** `earlier` and `one of` pick by position in the
   order the values entered; counting from the newest keeps a later step's pick when an earlier step is
   deleted, as Hypothesis does. Changes every generated case and the meaning of a lowered pick, so it is a
   separate measurement.

The routing choices remain one or more per message the dependencies hold, so a deletion that changes what
is held still moves them; that is the open question on shrinking routed deliveries, not settled here.

## Decision

Option 1: the two bits stay conditional. Option 2 was prototyped and measured, and reached larger cases;
option 3 was not measured, since it builds on 2.

### Measured

The loyalty benchmark, six bugs with twenty seeds each, with the passes of ADR 0068 in both. Drawing the
two bits always changes every generated case, so the seeds are not the same cases; the counts are over
the benchmark, as ADR 0066 says to judge.

| | Bits conditional | Bits always drawn |
|---|---|---|
| Seeds at their minimal case | 85 of 117 | 78 of 116 |
| Shrinks that spent the budget | 44 | 39 |
| Runs | 92,285 | 89,587 |

One seed of `error-swallowed` no longer finds the bug within its budget. By bug, seeds at their minimal
case: `count-not-set` 9 to 12 and `refund-before-award` 16 to 14, `error-swallowed` 18 to 14,
`expiry-from-now` 9 to 6, the rest unchanged. The step after a deleted one keeps its action more often, as
intended, but two choices more per step is two more places for the passes that lower and delete choices
to spend runs, and the cases that stall still stall on the routing choices, which this leaves as they are.

## Consequences

- A deletion by choices keeps moving the next step's choices when it changes what is owed or waiting;
  rebuilding (ADR 0068) remains the repair for that.
- The stable encoding Hypothesis uses for its stateful tests does not carry over on its own; what would
  is left with the open question on shrinking routed deliveries.
