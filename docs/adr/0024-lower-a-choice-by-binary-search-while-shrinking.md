# 0024. Lower a choice by binary search while shrinking

- **Status:** Accepted
- **Date:** 2026-10-29
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0020](0020-time-in-the-dsl.md),
  [0023](0023-draw-one-of-in-the-order-values-entered-the-state.md),
  [open questions: verification of the framework](../open-questions.md#verification-of-the-framework)

## Context

The shrinker (ADR 0008) tries a fixed list of candidates: deletions of spans and blocks first, then lowered
single choices, then lowered pairs. It keeps the first candidate that fails the same way and is smaller, and
then starts the list again from the top. A choice is lowered to 0 first, then to `v − v/2`, `v − v/4`, …,
`v − 1`.

Lowering a large value therefore goes one halving per restart, and every restart first re-runs the
deletions, which cannot succeed again once the case is short. In `sessions`' `sliding-get` (seed 0), the
case was down to three steps after 36 attempts; the other 964 went into lowering `create`'s ttl from 31,690
(seconds above the 1s minimum) to 1, at about 40 runs per halving. It reached its minimal case on the last
attempts of its budget of 1,000. Durations in seconds (ADR 0020) make such values common.

## Options considered

1. **A larger budget.** Hides the cost; every test case is a real request to a real service.
2. **Binary search after a successful lowering.** When lowering one choice succeeds, find the smallest
   value of that choice that still fails, between 0 (tried first, so known not to fail) and the value that
   failed, before starting the list again. About `log₂ v` runs per value instead of about 40 per halving.
3. **Run each pass to its end before going back to the deletions**, as Hypothesis does. Saves more, also on
   deletions, but changes the shrinker's structure and the order in which it reaches a local minimum.

## Decision

We will lower a choice by binary search (option 2). It applies when the candidate that succeeded differs
from the best sequence in one choice only, and lowers it; it stops when a lowered value changes the
sequence's length or the choice itself, since what follows is then drawn differently. Every run counts
against the budget as before. Option 3 stays possible if shrinking is still too slow.

## Consequences

- With the same seeds and the same shrunk cases, every bug of the corpus needs fewer shrink attempts in
  VMs. `sessions`: `inclusive-expiry` and `expired-refresh` 449 → 249, `refresh-from-creation`
  605 → 297, `sliding-get` 1,000 → 412. `accounts`' `exact-withdraw` 727 → 423, `kv-store`'s
  `stale-overwrite` 869 → 518, `attachments`' `missing-notify` 409 → 230. No bug now uses more than 518.
- A runtime test lowers a number above 10⁹ in a list: 67 to 126 attempts over 20 seeds, against 234 to 461
  before. It fails if a seed needs more than 150.
- The local minimum is the same kind as before: no single candidate gives a smaller failing sequence.
  Binary search assumes that the values below one that fails mostly fail too; where they do not, it ends
  at a failing value no worse than the one it started from, and the passes go on from there.
- This settles the open question on shrinking `sessions` within budget.
