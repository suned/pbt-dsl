# 0066. Judge shrinking by an order and a ratchet, and measure it over seeds

- **Status:** Accepted
- **Date:** 2026-11-30
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0006](0006-layout-of-a-reference-corpus-entry.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0028](0028-generate-structured-and-invalid-input.md),
  [0065](0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md); open questions "Shrinking
  routed deliveries", "Shrinking a threshold over a sum", "Timing noise"

## Context

Each acceptance test of the corpus generates test cases with seed 0, shrinks the first failure, and checks
the result in two ways. The violation must have the expected kind. The shrunk case must also be no larger
than the variant's known minimal case in every one of four measures: steps, characters, the sum of
integers, and list elements (ADR 0006, 0028).

That criterion has failed in three ways since ADR 0058 and 0065.

- **It judges one trajectory.** The seed leads to a first failing case, and the greedy shrinker leads from
  there to a local minimum. Any change to generation, to the search, or to the passes moves that path. A
  test then fails because the run ended at a different local minimum, not because shrinking got worse.
  Doing the same change again with another seed can give the opposite result. `parcels-over-ten` and the
  three interpreter tests that rejected the two tiers of ADR 0065 were judged on one seed each.
- **Its order is partial, and it is not the shrinker's order.** The shrinker minimises its choices in
  shortlex order (ADR 0008). The harness instead requires the case to be no larger in each of the four
  measures. Under that rule, two cases can each fail to be no larger than the other.
  - `notes`' `first-page-only` shrank to three steps with an imported list of two notes. Its recorded
    minimal case had four steps and no list.
  - The three-step case is smaller by steps, but it was reported as larger because it has two list
    elements. The manifest had to be rewritten for that.
- **Its escape hatch hides regressions.** Fifteen tests check only that a bug is caught, through
  `assert_caught_unshrunk`, because the shrinker is known to stop short for them. From then on they guard
  nothing about shrinking. If `content-dedup` got worse, going from five steps to fifteen, no test would
  fail.

### Prior art

No tool guarantees a minimal case. Hypothesis's shrinker aims for "a value such that no shrink pass can make
progress, i.e. that we are at a local minimum for each shrink pass" ([shrinker.py][hyp-shrinker]).
MacIver and Donaldson say that reducers used in practice "are instead only local minimizers", and that
larger inputs "offer more opportunities to get stuck in local minima" ([ECOOP 2020][ecoop]). QuickCheck's
greedy `shrink`, delta debugging's 1-minimality, and C-Reduce's fixpoint over its passes all promise only a
local minimum.

How tools that are well known for shrinking judge their own shrinkers:

- **Hypothesis**, in [`tests/quality/`][hyp-quality]:
  - Its gating tests run *derandomized*, to avoid flaky tests ([`minimal`][hyp-minimal]).
  - Most assert the exact canonical value. Where several minima are acceptable, they assert one of a set,
    or a property that every acceptable minimum has ("a subset of {0, ""}").
  - Hard cases run on two or three named seeds, or must pass five of five runs.
  - Some tests check normalisation: they shrink from many starting points, such as a poison planted at
    every leaf or a generated lower bound, and require that every start reaches the same result.
  - Some assert a bound on how many runs shrinking takes as well as on the result.
  - The variation over seeds is measured separately, by an opt-in benchmark. It runs each test five times,
    randomized, with the old and the new shrinker, and compares the runs they take.
- **The [shrinking challenge][challenge]** runs each problem 100 times per library. It reports how many
  distinct results came out, how often each did, and the mean runs with a 95% confidence interval. For
  example, jqwik's `bound5` gave 45 distinct results, the most common in 43% of runs, while Hypothesis
  always reached one.
- **The reduction literature** reports final size, the number of runs and the time, over many subjects
  with a few repetitions each. It compares reducers with paired tests on the same subjects: MacIver and
  Donaldson over 200 starting cases per generator, and the [ICSE 2025 follow-up to ProbDD][probdd2] with 5
  runs per benchmark. Keles, Miao and Lampropoulos ([Evaluating Shrinking, 2026][keles]) measure quality
  and cost separately, as distance to an exhaustively found minimum and time per unit of progress.

None of them gates on one seed reaching a recorded minimum. The common pattern is to gate on fixed seeds
with an exact or set-valued criterion, and to measure across seeds without gating.

Our runs cost far more than theirs. Each run is a test case against real services, about two seconds on a
real system's referral specification, and the corpus's VM suite takes over an hour. A gate over many seeds
against the real services is out of reach, but against the in-memory fakes of `detection.rs` it is cheap.

## Options considered

1. **Keep the criterion and update manifests or mark tests unshrunk when a trajectory moves.** That is what
   ADR 0065 did. Each change costs a judgment per test, and every test marked unshrunk stops guarding
   anything.
2. **Compare in one total order instead of four measures.** Fewer steps is smaller. On equal steps, compare
   list elements, then characters, then the sum of integers. Steps go first because deleting steps is what
   the shrinker does first and what a reader values most. The `first-page-only` case above would have
   passed. The order is still not the shrinker's own: that one is over choices, which the corpus's
   abstract cases do not keep.
3. **A ratchet for known stalls.** Instead of `assert_caught_unshrunk`, a test records the size its stall
   reaches today and fails if a later run is larger. The recorded size may only go down, and each ratchet
   names the open question that explains it. A regression in a stalled bug is then caught, and an
   improvement shows up as a ratchet to lower.
4. **Gate on several seeds against the real services**, such as "minimal on at least four of five seeds".
   This is the most direct cure for judging one trajectory, but it multiplies the suite's cost, and the
   VM suite is already over an hour. It also makes the gate depend on timing noise five times as often.
5. **Measure over seeds without gating.** An opt-in test runs each corpus bug as a process with N seeds,
   10 by default. For each bug it reports:
   - the share of seeds that reached a case no larger than the minimal one;
   - the number of distinct shrunk sizes;
   - the median and largest number of shrink runs;
   - how many seeds spent the budget rather than reaching a fixpoint.

   A change to the shrinker, to generation or to the search records this table before and after, on the
   same seeds, as ADR 0065 did with `detection.rs`. This is the same split as Hypothesis's benchmark and
   the shrinking challenge.
6. **Gate on many seeds against the fakes.** `detection.rs` already shrinks nine bugs with 100 seeds each,
   and today every seed reaches the minimal case. As a gate with fewer seeds, it would catch a change that
   makes a cheap bug shrink worse on some seeds. That is the kind of regression a single-seed corpus test
   can miss, or report by chance. Its cost in CI is not yet measured.
7. **Check local minimality after shrinking.** Try deleting each step of the result, and fail if a smaller
   case still fails. This is ADR 0004's "locally minimal" property and ddmin's guarantee. The shrinker
   already ensures it whenever it reaches a fixpoint. A stall that spends the budget would fail it, so it
   adds nothing that option 5's budget count does not show.
8. **Statistical comparison (Wilcoxon, permutation tests).** This is the literature's method. With ten
   seeds of a few runs each it has little power, and the table of option 5 is enough to read.

## Decision

Options 2, 3 and 5. Option 6 is to be decided once its cost in CI is measured.

- The corpus harness compares a shrunk case with the known minimal case in the total order of option 2.
  This replaces the comparison by each measure in ADR 0006 and 0028. The violation kind and the failing
  check are judged as before.
- `assert_caught_unshrunk` is replaced by a ratchet. The test gives the size its stall reaches, in the same
  order, and names the open question. Bugs that are caught by another symptom (`assert_caught_as`) are not
  compared, as before.
- The gating tests keep their fixed seeds.
- An opt-in test measures the corpus over seeds as in option 5, against the process mode, and prints the
  table. A record that changes the shrinker, generation or the search includes that table before and
  after the change.
- A test fails only when its result is larger than its minimal case or its ratchet. A trajectory that moves
  to a case that is different but no larger is not a failure.

## Consequences

- A change that moves trajectories no longer fails tests whose results are as small as before. It fails
  only when a result is larger by the total order. Then the table over seeds shows whether shrinking got
  worse on most seeds or only on the one the test uses.
- The fifteen unshrunk tests guard their stalls again, and fixing a stall shows up as a ratchet to lower.
- The total order is a judgment on which cases are simpler. It disagrees with the shrinker's shortlex
  order over choices on some pairs of cases: for example, one step with a long list against two steps with
  none. Where that matters, it is the harness that is wrong, not the shrinker. The order can be revised
  without touching the runtime.
- Steps first lets a case with fewer steps pass however much larger its other measures are. Three steps
  with a list of fifty elements counts as smaller than four steps with no list. The shrinker would rarely
  end there, since every element costs choices. Capping how much the other measures may grow would block
  it, at the cost of a threshold to choose and explain, and is not done.
- A test can still fail on its one seed while most seeds are fine, the remaining cost of option 4 not
  being taken. The table over seeds tells such a case apart. If it happens often, the test's seed can be
  changed with a reason, as `assert_caught_with_seed` already allows.
- ADR 0006's and 0028's comparison by each measure is superseded in part; their status lines say so.
- ADR 0004's comparison against the shrinking challenge is still not done. Its problems are cheap to run
  and come with published results for other libraries, so they would make a measure over seeds that does
  not depend on our corpus. That is left for a later record.

[hyp-shrinker]: https://github.com/HypothesisWorks/hypothesis/blob/master/hypothesis/src/hypothesis/internal/conjecture/shrinker.py
[hyp-quality]: https://github.com/HypothesisWorks/hypothesis/tree/master/hypothesis/tests/quality
[hyp-minimal]: https://github.com/HypothesisWorks/hypothesis/blob/master/hypothesis/tests/common/debug.py
[ecoop]: http://www.doc.ic.ac.uk/~afd/papers/2020/ECOOP_Hypothesis.pdf
[challenge]: https://github.com/jlink/shrinking-challenge
[probdd2]: https://arxiv.org/html/2408.04735v4
[keles]: https://arxiv.org/html/2608.09935
