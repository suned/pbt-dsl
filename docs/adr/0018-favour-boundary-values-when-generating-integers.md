# 0018. Favour boundary values when generating integers

- **Status:** Accepted
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [open questions: DSL](../open-questions.md#dsl)

## Context

With `corpus/accounts` specified (ADR 0015), two of its planted bugs were found slowly with seed 0:
`zero-deposit` after 90 test cases and `self-transfer` after 208. The specification is a natural one, and
the framework, not its author, should make such bugs easy to find.

`zero-deposit` accepts an amount of exactly 0. `integer between -1000 and 0` drew every value equally often,
so 0 came up once in 1001 draws. `self-transfer` needs a transfer whose two accounts are the same existing
one, with enough money in it.

Two common remedies were measured, against in-memory fakes of both corpus services with all nine planted
bugs, over 100 seeds each and up to 3000 test cases (`crates/pbt-dsl/tests/detection.rs`):

1. **Boundary values.** One integer in four is a boundary value of its range: the value closest to 0,
   either end, or the value next to an end. QuickCheck and Hypothesis do the same, because off-by-one bugs
   sit there.
2. **Swarm testing** (Groce et al., 2012). Each test case prefers a random half of the actions and of the
   alternatives of each `random` definition, so that some test cases concentrate on a few actions.

Median test cases until the bug was found, and in brackets the seeds out of 100 that found it within 100
test cases:

| Bug | Baseline | Boundary values | Swarm | Both |
|---|---|---|---|---|
| kv-store empty-value-crash | 2 (100) | 2 (100) | 2 (100) | 2 (100) |
| kv-store delete-noop | 6 (100) | 6 (100) | 10 (100) | 10 (100) |
| kv-store stale-overwrite | 13 (100) | 13 (100) | 16 (97) | 16 (97) |
| kv-store size-overcount | 4 (100) | 4 (100) | 12 (99) | 12 (99) |
| accounts zero-deposit | 448 (13) | 10 (100) | 724 (11) | 11 (100) |
| accounts exact-withdraw | 84 (60) | 73 (63) | 192 (35) | 201 (30) |
| accounts self-transfer | 70 (64) | 60 (68) | 126 (44) | 147 (36) |
| accounts reused-id | 9 (100) | 7 (100) | 26 (91) | 30 (93) |
| accounts thousands | 6 (100) | 6 (100) | 16 (98) | 21 (100) |

No configuration raised a false alarm on the correct services. Boundary values left shrink attempts about
the same; swarm testing roughly doubled them. With boundary values the shrunk case was one step longer than
the known minimal case for 5 seeds of `exact-withdraw` and 1 of `self-transfer`, where the baseline always
reached it.

## Options considered

1. **Boundary values, always on.** No syntax. Shrinking is unchanged in kind, because the choice that
   selects a boundary value is a separate one whose smallest value means "any value".
2. **Swarm testing.** Helps in large specifications with many actions, where a test case otherwise spreads
   thin. With 4 to 7 actions, as in the corpus, it mostly removes the steps a bug needs (the deposit before a
   transfer), and made every bug slower to find.
3. **Leave it to the specification.** A narrower range, or `random existing = one of balances` for the
   success paths, also works, but puts the burden on the author and trades away coverage of other paths.
4. **Ways for a specification to ask for values** (fixed lists, boundaries, weights). That is the open
   question on the generation language, and syntax, which this record does not decide.

## Decision

`integer between a and b` draws a boundary value one time in four (option 1): the value in the range
closest to 0, `a`, `b`, `a + 1` and `b - 1`, simplest first. Otherwise it draws any value in the range, as
before. Swarm testing is not adopted now.

## Consequences

- `zero-deposit` is found within 100 test cases for every seed, instead of 13 in 100; the other accounts
  bugs are found a little sooner, and kv-store, which has no integers, is unchanged.
- How often a specification's actions and values occur is still the framework's choice. A specification
  cannot yet ask for boundary values, fixed lists or weights; that stays in the open question on the
  generation language.
- Swarm testing can be measured again when a corpus entry has many actions.
- `self-transfer` is still found slowly (median 60 test cases). It needs two arguments to be the same
  existing account, which is a matter of how often values repeat, not of boundaries.
- A weakness of the shrinker, already present before this change, showed up: `thousands` reaches its
  two-step minimal case on about 65 of 100 seeds. On the others it stops at two deposits that together reach
  1000, because the shrinker only ever lowers values, and merging two deposits into one needs one of them to
  grow. A shrinking pass that moves value between two choices, as Hypothesis has, is the follow-up. The
  corpus tests use seed 0, which reaches the minimal case.
- `tests/detection.rs` in `pbt-dsl` measures detection and shrinking over many seeds. Changes to the
  generators or the shrinker are measured with it, before and after.
