# 0071. Give a pass that keeps failing way to the next

- **Status:** Proposed
- **Date:** 2026-12-02
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0065](0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md),
  [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md),
  [0069](0069-spend-fewer-runs-guessing-a-shift-after-a-deletion.md)

## Context

The shrinker runs its passes in a fixed order, every candidate of each, going on from where the last
improvement was found and ending after a round in which nothing was accepted or at the budget (ADR 0008,
0065). Which pass is worth running depends on the case: on the loyalty benchmark of
`crates/pbt-dsl/tests/detection.rs`, deleting a span succeeds in 12% of its runs and realigning after a
deletion in 1%, but on a case whose commands are all needed, deleting spans fails every time while lowering
a choice may be what is left. ADR 0065 tried the cheap passes first in a fixed order and reached larger
cases (57 seeds at their minimal case rather than 68), because a fixed order is wrong for some cases
whichever it is.

Hypothesis's shrinker, read for ADR 0069, orders adaptively: each pass runs until it has failed 20 times
in a row, then gives way to the next, "which implicitly boosts shrink passes that are more likely to
work"; after each pass the passes are sorted so that those that shortened the case go first and those that
did nothing last; and it stops when every pass has tried every candidate against the current case without
change. Its passes are driven by a tree of the choices each has tried, so a pass that gave way resumes
later where it left off.

## Options considered

1. **Keep the fixed order.** Simple; the cost of a pass that is not working on this case is every one of
   its candidates, each round.
2. **Give way after a streak of failures, then finish exhaustively.** A pass that fails 20 runs in a row in
   a round gives way to the next pass for the rest of that round; a candidate the cache already rejects
   does not count. A round that accepts nothing while some pass gave way is run again without giving way,
   so that shrinking ends at a case no pass can improve, as before. One number, no reordering.
3. **Reorder the passes by their last outcome as well.** As Hypothesis does. More moving parts; what it
   adds over option 2 is that a working pass is reached sooner in the next round, which going on from the
   last improvement already gives.

## Decision

Option 1, for now: the fixed order stays. Option 2 was prototyped in five forms and measured; the one that
gains on the loyalty benchmark ends one corpus case a step larger than its known minimal case, and the
forms that keep that case gain nothing. The prototype is on the branch `give-way-prototype`.

### Measured

The loyalty benchmark, six bugs with twenty seeds each, with the passes of ADR 0068 in both. Runs are the
shrinker's over the 117 shrinks; "budget" is how many shrinks spent all 1,000 runs. Times were measured
with other benchmarks running alongside, so only the runs are exact.

| | Fixed order | Giving way |
|---|---|---|
| Seeds at their minimal case | 85 of 117 | 94 of 117 |
| Shrinks that spent the budget | 44 | 31 |
| Runs | 92,285 | 82,385 |
| Time spent shrinking, summed | 1,321 s | 1,106 s |

By bug, seeds at their minimal case: `award-per-delivery` 13 to 16, `refund-before-award` 16 to 17,
`error-swallowed` 18 to 19, `expiry-from-now` 9 to 13, the other two unchanged. Seed 0 of every bug ends
at a case as small as before; over all seeds, 15 end smaller and 5 larger. The passes that guess a shift
after a deletion still take 48,000 of the 82,000 runs, in the rounds run without giving way; realigning
after a deletion is accepted 35 times rather than 229, because the passes that were waiting behind it now
get to the case first.

The kv/accounts benchmark, nine bugs with 100 seeds each: every seed reaches its minimal case, as
before, with median runs for `delete-noop` 186 to 179 and `stale-overwrite` 303 to 284, `exact-withdraw`
82 to 85 and `self-transfer` 81 to 84, the rest within one.

With ADR 0069's narrowed passes as well: 84 seeds at their minimal case, 62,187 runs, and seed 0 of five
bugs larger, the same five as the narrowing alone; the saving of the cut is not worth its cases.

The fixed-seed acceptance tests of `crates/pbt-dsl` and `crates/pbt-runtime` all hold. Of the corpus's,
`fulfilment`'s `duplicate-reserve` ends at six steps rather than its known minimal five, deterministically:
traced, both shrinkers take the same first eight improvements, then the fixed order finds a realignment
at the 47th candidate of that pass, where giving way had left the pass after 20 and a lowering pass found
something else first; the greedy path from there ends at two stock steps of one unit where the minimal
case has one of two.

The other forms measured, each on the loyalty benchmark with the same judging:

- Giving way after 50 failures rather than 20: 86 seeds at their minimal case, 89,851 runs, seed 0 of
  three bugs larger; the corpus gates hold.
- Giving way only for the five passes with under 2% acceptance: 92 seeds, 80,599 runs, seed 0 of
  `count-not-set` larger; `duplicate-reserve` six steps.
- Resuming a pass where it gave way, by rotating its candidates in the next round: `duplicate-reserve`
  still six steps, since the lowering pass gets its improvement in before the pass resumes.
- Reaching the lowering passes only once every deleting pass has been tried in full, the deleting passes
  giving way among themselves and resuming: 84 seeds, 92,282 runs, `duplicate-reserve` five steps, but
  `fulfilment`'s `content-dedup` over its ratchet on magnitude, 14 rather than 12.

## Consequences

- Every change to the order the passes are tried in changes which local minimum some greedy shrink ends
  at, and over the corpus's gates and the loyalty seeds, each form measured loses a case somewhere. A
  scheduling change is to be judged on all of them, not on the benchmark alone.
- The form that gives way after 20 failures on every pass is a trade the judging of ADR 0066 does not
  allow: nine more loyalty seeds at their minimal case and 11% fewer runs against one corpus case a step
  larger. If the judging changes, that is the form to take.
- With rebuilding (ADR 0068) in place and neither fewer candidates (ADR 0069) nor another order (this
  record) saving runs without losing cases, the lever left for time is what a run costs, not how many
  there are.
