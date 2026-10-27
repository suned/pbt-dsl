# 0008. Write the PBT runtime with choice-sequence shrinking

- **Status:** Accepted
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0002](0002-implementation-language-rust.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0006](0006-layout-of-a-reference-corpus-entry.md),
  [open questions: PBT runtime](../open-questions.md#pbt-runtime)

## Context

The PBT runtime generates inputs and command sequences, runs them against the SUT and shrinks failures. Its
requirements differ from those of most PBT libraries:

- shrinking must work across a command sequence and the data inside its commands together;
- every test case is expensive, because it involves restarting or restoring a real process or VM and
  making network round trips;
- any failure must be reproducible from a recorded artifact, and a false alarm counts as a framework bug
  (ADR 0004).

## Options considered

1. **Depend on `proptest` and `proptest-state-machine`.** Mature, and gives generation, stateful sequences
   and shrinking at once. Shrinking is type-directed, so shrinking a sequence and the values inside it do
   not compose well. Replay rests on seed files, and the design assumes cheap test cases.
2. **Depend on `quickcheck`.** Simpler than `proptest`, with the same type-directed shrinking and no
   stateful support.
3. **Depend on `arbitrary` or `bolero`.** These draw values from a byte buffer, which is close to option 4,
   but they are built for fuzzing. They have no stateful testing and little or no shrinking.
4. **Write our own runtime that records its random choices and shrinks the record**, in the style of
   Hypothesis. More work up front, but shrinking composes across all generators, and replay is exact.

## Decision

We will write our own runtime. It works as follows.

- **Choice sequences.** Every generator, including the generator of command sequences, gets its randomness
  by drawing bounded integers from one choice source. A test case is fully described by the sequence of
  choices it drew. A seed produces a choice sequence, and running a recorded sequence again reproduces the
  test case exactly.
- **Generators are written so that smaller choices give simpler values.** A choice of 0 gives the simplest
  value. A collection draws a "one more element?" choice before each element, so deleting a span of
  choices deletes elements.
- **Shrinking edits the choice sequence**, never the generated values. It deletes spans, lowers single
  choices and similar passes, and keeps an edit only if the replayed test case still fails in the same way:
  the same violation kind from the same check. A kept edit makes the sequence strictly smaller in shortlex
  order (shorter first, then lexicographically smaller). That order is well founded, so shrinking always
  terminates.
- **Cost awareness.** Budgets count test cases and shrink attempts, not time. A cache of choice sequences
  already run skips repeated test cases during shrinking.
- **Failure confirmation.** Before reporting, the runtime replays the shrunk case several times. A failure
  that does not reproduce every time is reported as nondeterministic, separately from violations.
- **The failure artifact** is the seed and the shrunk choice sequence.

The runtime's own guarantees are tested with `proptest` as a development dependency, as ADR 0004 requires.
These guarantees are: generated values stay inside the declared space, the same seed gives the same run,
replay reproduces a failure, and shrinking terminates with a result that still fails and is locally
minimal.

## Consequences

- This settles the "Shrinking strategy" and "Build or depend" questions. It answers part of
  "Determinism and replay": the artifact contains the seed and the choice sequence, while recording the
  environment stays open.
- Shrinking quality depends on how generators map choices to values. Every generator has to follow the
  "smaller choice, simpler value" rule, including the generators that the DSL later produces.
- We maintain the runtime ourselves, including shrink passes that libraries already provide.
  Hypothesis's published design is the reference for those passes.
- Shrinking a failure costs one SUT test case per attempt. Shrink budgets and the cache directly affect how
  long a failing run takes.
- Concurrency testing is not covered, and stays open.
