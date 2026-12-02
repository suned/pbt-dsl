# 0069. Spend fewer runs guessing a shift after a deletion

- **Status:** Proposed
- **Date:** 2026-12-02
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0029](0029-shrink-structured-values-by-zeroing-and-realigning-spans.md),
  [0065](0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md),
  [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md),
  [0068](0068-rebuild-a-test-case-without-a-command-while-shrinking.md)

## Context

The goal is still to spend less time shrinking without reaching larger cases. With rebuilding in place
(ADR 0068), the loyalty benchmark of `crates/pbt-dsl/tests/detection.rs` spends 92,285 runs over 117
shrinks, and 60,000 of them go to the four passes that delete a span and guess how the choices after it
moved: deleting a span and inserting or removing a choice where one of the next four spans starts (ADR
0029, 21,441 runs for 229 accepted candidates), deleting a span and moving the choices of a span inside it
onto a later span (16,413 runs, 40), deleting blocks of eight, four, two and one choices (15,425 runs, 47)
and lowering two equal choices together (6,819 runs, 16). Deleting a span, zeroing it, lowering one choice,
bisecting and deleting runs succeed in 10% to 44% of their runs; these four in 0.2% to 1.1%.

Dropping or narrowing them was measured before rebuilding existed and reached larger cases (65 seeds at
their minimal case rather than 68), because they were the only repair for a later command whose choices a
deletion had moved. Rebuilding is that repair done by meaning, so what they still find is what rebuilding
does not: a deletion by choices that happens to merge two deliveries, or a shift that leaves a command
drawing a different value that still fails.

Where each pass's acceptances come from, measured on the same benchmark before rebuilding:

- Realigning: 278 of 353 at the first two following spans; removing a choice succeeds twice as often as
  inserting one; spans of one choice give 245 of the 353.
- Moving choices: 40 of 51 onto a span within eight choices of the deleted one, and 40 of 51 from an inner
  span of two or more choices.
- Lowering the next choice: 31 of 46 at the first following span.
- Deleting blocks: 13 of 96 for blocks of eight, in 4,283 runs.
- Lowering two equal choices: 12 of 21 within four choices of each other, in 735 of 6,400 runs.

Two outside references were read for this record. Hypothesis, whose shrinker ADR 0008 follows, has no pass
that guesses a shift after a deletion: its only repair is for a draw that changed size, and a later draw
that changed meaning is a candidate like any other. Perses (Sun et al., ICSE 2018) reduces programs by
generating only candidates that are valid by construction, and reports 29% of the test runs of
hierarchical delta debugging and 10% of C-Reduce's, at 1.9 and 2.6 times the speed; C-Reduce, with its
many domain-specific passes, still ends 2.85 times smaller. Rebuilding is our valid-by-construction pass,
and these four are our domain-specific ones: cutting them should save runs and may cost size on some seeds.

## Options considered

1. **Keep the four passes as they are.** No risk to the result; 65% of the runs stay where 0.5% of the
   acceptances are.
2. **Narrow each to where its acceptances are.** Realign only at the first two following spans; move
   choices only onto a span within eight choices, from an inner span of two or more; lower only the first
   following span's choice; delete blocks of four, two and one; lower two equal choices only within four of
   each other. Keeps most of what they find at a fraction of the runs.
3. **Drop all but realigning, narrowed.** The three with 0.2% to 0.3% acceptance go entirely. Saves the
   most; loses whatever only they found.

## Decision

Option 1: the four passes stay as they are. Options 2 and 3 were prototyped and measured against the
loyalty benchmark, judged as ADR 0066 says, and both end seed 0 of five bugs at a larger case.

### Measured

The loyalty benchmark, six bugs with twenty seeds each, with the passes of ADR 0068 in all. Runs are the
shrinker's over the 117 shrinks; "budget" is how many shrinks spent all 1,000 runs; "seed 0 larger" is how
many bugs' seed 0, the seed the acceptance tests use, ends at a larger case than before.

| | As they are | Narrowed (option 2) | Dropped (option 3) |
|---|---|---|---|
| Seeds at their minimal case | 85 of 117 | 82 | 84 |
| Shrinks that spent the budget | 44 | 14 | 5 |
| Runs | 92,285 | 66,060 | 46,152 |
| Seeds smaller / larger than before | | 8 / 13 | 10 / 16 |
| Seed 0 larger | | 5 of 6 bugs | 5 of 6 bugs |

Both cuts end almost every shrink before the budget, at a case the remaining passes cannot improve, and
on seed 0 of five bugs that case is larger: `count-not-set` seven steps rather than four,
`award-per-delivery` nine rather than seven, `refund-before-award` seven rather than five,
`expiry-from-now` nine rather than seven, `error-swallowed` six rather than four. The two cuts share the
narrowing of realigning to the first two following spans, and the third and fourth spans gave 75 of its
353 acceptances; what they repair is what no other pass does.

With giving way (ADR 0071) in place, which takes the loyalty benchmark to 94 seeds at their minimal case
in 82,385 runs: narrowed as option 2, 84 seeds, 62,187 runs, seed 0 of the same five bugs larger;
narrowed as option 2 but with realigning left as it is, 91 seeds, 13 shrinks at the budget, and seed 0 of
`count-not-set` at eight steps rather than four. Each of the four passes repairs something on some seed
that no other pass does, and the shrinker's greedy path from a seed's failing case ends at a larger local
minimum without it.

## Consequences

- The four passes keep their 60,000 runs on this benchmark; the time saving has to come from running them
  less often on cases where they are not working (ADR 0071), not from trying fewer candidates.
- A pass's acceptance rate over the benchmark says little about whether it is needed: each of these finds
  something on some seed that nothing else does, and the greedy shrink ends at a larger local minimum
  without it. A pass should be cut on the ratchets and seed-0 cases, not on its rate.
- The Perses result, that valid-by-construction candidates make guessing passes unnecessary, did not carry
  over: rebuilding keeps a command's meaning, and what these passes find is a case with a different
  meaning that still fails.
