# 0023. Draw `one of` in the order values entered the state

- **Status:** Accepted
- **Date:** 2026-10-29
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0020](0020-time-in-the-dsl.md), [open questions: verification of the framework](../open-questions.md#verification-of-the-framework)

## Context

ADR 0015 made `one of <state>` draw "in sorted order, so the smallest is the simplest". A choice is an
index into the members of the set (or the keys of the map), sorted by value.

That is fine while the values come from the specification or are numbered by the service, as in
`accounts`. It goes wrong once the service chooses them at random, as `sessions` does with its tokens:
the sorted order of the tokens is random, so which session a choice picks depends on the tokens the service
returned. Two consequences, both seen:

- **A seed does not fix a run.** The tokens come from the guest's random number generator. Every restore
  of one saved VM starts from the same generator state (ADR 0007), but each run saves a new VM, so the
  tokens change from run to run. With the same seed, `sliding-get` was caught after 38 test cases in one
  run and 18 in another, and shrinking ended in different places.
- **Shrinking is harder than it needs to be.** Deleting a `create` step, or changing a token-dependent
  step, reorders the remaining tokens at random, so the later `one of` choices move to other sessions.
  `refresh-from-creation` and `sliding-get` were sometimes not shrunk to their known minimal cases within
  the budget of 1,000 shrink attempts, and `devbox run test-vm` failed.

Nothing about this is specific to tokens or to VMs: any service that returns random identifiers (UUIDs,
random slugs) has it, with or without isolation.

## Options considered

1. **Give the guest's random number generator a fixed seed per run.** Makes VM runs repeatable. It does
   nothing for `--no-isolation`, for generators the service seeds itself, or for shrinking: deleting a step
   still shifts the generator's output, and with it the order of every later token.
2. **A larger shrink budget for `sessions`.** Hides the symptom; runs stay irreproducible.
3. **Draw `one of` in the order the values entered the state.** A choice of 0 means the member that has
   been there longest, whatever its value. Repeatable for any service whose behaviour does not depend on
   the values it chose, which a specification already has to assume to state its responses.

## Decision

We will draw `one of <state>` in the order its members entered the state, oldest first:

- A member enters a set when an `afterwards … in <state>` line inserts it, and a key enters a map when an
  `afterwards <state>[k] becomes …` line gives it its first value. Lines take effect in the order they are
  written.
- A member that is removed loses its place; if it enters again, it goes to the end.
- When a whole state `becomes` a new set or map, the members it already held keep their place and new ones
  follow in sorted order, as nothing else orders them. The initial value of a state is ordered the same way.
- The first member, the oldest, is the simplest, and shrinking moves towards it.

This replaces only ADR 0015's ordering of `one of`. The order is generation state, like the values drawn
for `earlier`: it is not part of the model, and sets and maps stay equal whatever order their members
entered in.

## Consequences

- With the change, three runs of `sessions` in VMs, with different tokens each time, were identical: every
  bug was caught after the same number of test cases and shrunk in the same number of attempts to its
  minimal case (`inclusive-expiry` and `expired-refresh` after 12 cases and 449 attempts,
  `refresh-from-creation` after 107 and 605, `sliding-get` after 18 and 1,000). `kv-store`, `accounts` and
  `attachments` still catch and shrink every bug. A test of the interpreter runs `sessions` against a
  fake whose tokens are scrambled by a salt, and checks that the run is the same for every salt.
- `sliding-get` uses the whole shrink budget and reaches its minimal case on the last attempts. It now
  does so in every run, but a change to the runtime or the specification can tip it over. Whether shrinking
  `timestep` steps needs to get cheaper stays open.
- A run is reproducible from its seed when the service's behaviour does not depend on the random values
  it chooses. A service whose behaviour does (one that fails only for some tokens) still varies from run to
  run; making the guest's generator repeatable stays possible as a separate decision.
- The language reference describes `one of` as drawing the oldest member first. Values the service numbers
  in increasing order, such as `accounts`' ids, are drawn in the same order as before.
- ADR 0015's status line records that its ordering of `one of` is replaced by this record.
