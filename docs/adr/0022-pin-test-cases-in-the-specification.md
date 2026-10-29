# 0022. Pin test cases in the specification

- **Status:** Proposed
- **Date:** 2026-10-29
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0006](0006-layout-of-a-reference-corpus-entry.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0014](0014-command-line-interface.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md), [0020](0020-time-in-the-dsl.md),
  [open questions: PBT runtime](../open-questions.md#pbt-runtime), [reporting](../open-questions.md#reporting)

## Context

A run draws random test cases, and a bug it found once may not be drawn again. ADR 0018 measured how
often: `self-transfer` needs a median of 60 test cases, and 32 seeds in 100 miss it within 100. Once a bug
is fixed, nothing makes sure the next run, or the next rewrite of the service, tries the case that found
it again. The same holds for a case the author knows matters, such as a session that is read at exactly
the second it expires, which generation reaches only by chance.

Most PBT tools let a user keep such cases and run them first in every run:

- **Hypothesis** has `@example(...)`, explicit values written next to the test, and an example database
  (`.hypothesis/`) that stores failing choice sequences locally and replays them first. The database is not
  meant to be committed. `@reproduce_failure` pastes an opaque blob tied to the exact Hypothesis version.
- **proptest** writes the seed of every failure to `proptest-regressions/*.txt`, meant to be committed, and
  replays those seeds first. A seed means something else once a strategy changes.
- **jqwik**, **fast-check** and **Hedgehog** take a seed (and a path or size) to replay a failure, and
  jqwik and fast-check also accept explicit examples.

The kinds that survive changes to the test are explicit values written in the test's own terms. The kinds
that record the generator's randomness (seeds, choice sequences) are exact, but break when the generators
change, and most tools keep them out of version control for that reason.

Three facts of this project shape the choice:

- **The specification is what a human reviews** (ADR 0011). A kept case that a reviewer cannot read is a
  line they have to take on trust.
- **Replaying a stale choice sequence does not fail.** In replay, a choice above its bound is clamped and a
  missing one is 0 (`crates/pbt-runtime/src/choices.rs`). After a specification adds an action, reorders
  the alternatives of a `random` definition or narrows a range, a recorded sequence still produces a valid
  test case, just a different one. A kept case would silently stop testing what it was kept for.
- **The specification is the oracle.** A test case is only a sequence of actions and their arguments; the
  model says what every response must be. A kept case therefore needs no expected responses, and stays
  right when the specification's expectations change on purpose.

A test case also costs a VM restore and real round trips (ADR 0008), so every kept case costs about as much
as a random one.

## Options considered

1. **What a kept case records.**
   - (a) **The seed**, as proptest does. The smallest record, but it replays the whole unshrunk run up to
     the failing case, and it breaks silently on any change to generation, including the framework's own
     (ADR 0018 changed every integer drawn).
   - (b) **The choice sequence**, the failure artifact of ADR 0008. Exact and cheap to replay, but
     unreadable, and it breaks silently when the specification changes (above).
   - (c) **The actions and their argument values, written in the specification's terms**, as the report
     already prints them (`deposit id 1, amount 1`). Readable, reviewable, and checked by `pbt check`: an
     action that was renamed or an argument that no longer exists is an error before anything runs, not a
     different test case. It cannot express what (b) can when a value is not a literal (below).
2. **Where kept cases live.**
   - (a) **In the specification**, as declarations next to the actions. The reviewer sees them, `pbt check`
     and `pbt fmt` cover them, and they move with the specification when it is copied to verify a rewrite
     (README, "Why"). They lengthen the file, and they are public syntax.
   - (b) **In a file next to the specification**, written by `pbt`. Keeps the specification to its
     statements of intent, and the tool can append to it. It is a second format to design and keep in step,
     and a reviewer can miss it.
   - (c) **In a local store that is not committed**, as Hypothesis's database. Useful during development, so
     the last failure is tried first after a fix, but it protects nobody else. It complements (a) or (b);
     it does not replace them.
3. **Values the service chose.** A case written with literals reproduces only if every value means the same
   thing each time. An account id is assigned by the service, but the state is reset for each test case, so
   `id 1` is the same account every time. A session token is random, so `get token "Kq…"` would ask for a
   token that does not exist, and quietly exercise the `not_found` rule instead of the one it was kept for.
   - (a) **Literals only.** Simple, and fails for every service that returns random identifiers.
   - (b) **A literal, or a reference to a value an earlier step bound with `any`**, such as "the token
     that step 1 returned". The report can print the reference wherever an argument equals a value an
     earlier step bound, so the case is copied as it is printed. This is how stateful testing libraries that
     keep cases readable handle it (symbolic references in quickcheck-state-machine and proptest's state
     machines).
4. **What a value must satisfy.** (a) **Its argument's type only**, so a kept case outlives a narrowed range
   and can state an edge case that generation never draws, as Hypothesis's `@example` allows. (b) Also its
   `random` definition, so a kept case means exactly a case generation could have drawn. Then narrowing a
   range invalidates kept cases, and the author has to widen a definition just to keep one.
5. **How a kept case runs.**
   - **When:** (a) **before any random test case, in every run, in the order written**, or (b) only on
     request. Kept cases exist to be tried every time; (b) defeats them.
   - **Budget:** (a) **in addition to `--cases`**, so the random budget keeps its meaning, or (b) counted
     in it.
   - **On failure:** (a) **reported as written, without shrinking**, with the name of the case, and
     confirmed by replay like any failure (ADR 0008), or (b) shrunk. A kept case is usually small already,
     and shrinking it means turning values back into choices, which not every generator can do (`text
     matching`).
   - **When it no longer applies:** a reference to a step that bound nothing (that step took another rule)
     means the case no longer says what it said. (a) **A mistake in the specification, exit code 2**, or
     (b) skip the step. Skipping hides it.
6. **How a case gets into the specification.** (a) **The agent or the author copies it from the report**,
   which prints the shrunk case in the same form. (b) `pbt run --keep` appends it. (b) is convenient, but a
   tool that edits the specification is new, and (a) needs nothing beyond making the report and the syntax
   agree. (b) can come later.

## Decision

1c, 2a, 3b, 4a, 5 (all a), 6a, if accepted. A local store of recent failures (2c) is left for later.

### The proposed syntax

A `case` declaration names a test case and lists its steps, one per line, each written as the report
prints a step: the action, then each argument's name and value. Every argument is given.

```text
// Withdrawing the whole balance succeeds.
case withdraw_everything {
  open
  deposit id 1, amount 1
  withdraw id 1, amount 1
}
```

A value is a literal, or `<name> from step <n>`: the value step `n` of this case bound to `<name>` with
`any`. In `sessions`:

```text
// A session is expired at the second it expires.
case expired_at_expiry {
  create ttl 1s
  timestep delay 1s
  get token token from step 1
}
```

The keyword is open: `case` matches "test case", the term used everywhere else, and `example` (Hypothesis,
jqwik) or `regression` (proptest) are the alternatives. A comment says why the case is kept; the name says
what it is.

### Meaning

- `pbt check` checks every case: the actions and argument names exist, every argument is given, values
  have the argument's type, and `from step n` names an earlier step of an action that can bind that name.
  Values need not lie in the argument's `random` definition.
- `pbt run` runs every case before the random test cases, in the order written, each from a fresh state as
  any test case is. They do not count against `--cases`, and `--cases 0` runs only them. A case that fails
  is confirmed by replay, reported with its name and steps as written, not shrunk, and the run ends with
  exit code 1, as for any violation.
- A `from step n` whose step did not bind that name, because another rule applied, is a mistake in the
  specification, reported with the case and the step, with exit code 2.
- The report prints a shrunk failure in this syntax, with `from step n` wherever an argument equals a value
  that an earlier step bound, so that it can be pasted as a case.
- `pbt fmt` lays a case out like the report: one step per line, arguments in the order the action declares
  them.

## Consequences

- A bug found once is tried in every later run, in the specification's own terms, and a reviewer sees what
  was kept and why. A case that stops making sense is an error from `pbt check`, not a test that silently
  changed.
- Kept cases travel with the specification, so they also run against a rewrite or a competing
  implementation of the service.
- Each case costs one test case per run. A specification that keeps many pays for them in every run, and
  `--cases 0` gives a fast run of only the kept cases.
- The report's format becomes part of the language: changing how the report prints a step changes the
  syntax of a case. This ties into the open "Failure output" question.
- The corpus measures whether generation finds planted bugs (ADR 0004, ADR 0018). Its specifications must
  not keep the minimal cases of their planted bugs, or the acceptance tests would pass without generation
  finding anything. Cases themselves are tested separately: a case that must catch a planted bug with
  `--cases 0`.
- The interpreter has to remember what each step bound, by step, and the report has to find which earlier
  binding an argument came from. Both are small.
- This does not settle "Determinism and replay": a case does not record the environment, and a case whose
  failure depends on the service's own nondeterminism is reported as nondeterministic like any other.

Work, once accepted:

1. `pbt-dsl`: `case` in the lexer, parser, checker, formatter and interpreter, including `from step n`.
2. `crates/pbt`: run cases before random test cases; `--cases 0`; report a failing case by name; print
   shrunk failures in case syntax.
3. A corpus test that a case catches a planted bug with `--cases 0`, without adding cases to the corpus
   specifications.
4. `docs/language.md`, and `case` in the README's table of concepts.

New open questions if accepted: a local store of recent failures, tried first (2c); `pbt run --keep`,
which appends the shrunk failure to the specification (6b); whether the shrinker should start from kept
cases, or use them to guide generation.
