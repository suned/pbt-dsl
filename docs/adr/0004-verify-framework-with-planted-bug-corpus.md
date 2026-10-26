# 0004. Verify the framework against a corpus of reference services with planted bugs

- **Status:** Accepted
- **Date:** 2026-10-26
- **Deciders:** project owner
- **Related:** [0002](0002-implementation-language-rust.md), [0003](0003-black-box-testing-over-network-protocols.md),
  [open questions: verification](../open-questions.md#verification-of-the-framework)

## Context

The framework's job is to say "this service violates its specification". It can fail that job in two ways:

- it **misses** a real violation, or shrinks a failure badly;
- it **reports a violation that is not there**. This includes failures caused by measurement noise or
  nondeterminism.

Both must be testable. Most of the framework will be built by agents across many sessions, so the tests must
also tell an agent, without asking a human, when a feature is done.

A correct verdict can only be checked against a known answer. A framework testing itself has no
independent oracle. That circularity has to be broken deliberately.

## Options considered

1. **Unit and integration tests per component only.** Necessary, but they do not show that the components
   together catch real bugs. They also give no measure of how good the framework is.
2. **Dogfooding: test the framework with itself.** Attractive later on, but circular. A bug in the runtime
   can hide bugs in the runtime.
3. **A corpus of reference services with planted bugs, plus per-component tests that use independent
   oracles.** Gives ground truth for end-to-end verdicts and a measurable definition of done. Costs the
   effort of building and maintaining the corpus.

## Decision

We will verify the framework at two levels.

### End to end: the reference corpus

A corpus of small reference services is the framework's main acceptance suite. Each service has:

- **a correct version.** The framework must report no violation for it, across many seeds.
- **planted-bug variants.** Each one differs from the correct version by a single deliberate defect, and
  the framework must report a violation for it.
- **expected outcomes per variant.** These say which kind of violation should be reported (response,
  invariant, side effect, resource bound, timeout). Where practical, they also give the known minimal
  failing case that shrinking should reach.

The services, variants and expected outcomes do not depend on the DSL, and can be built before it exists. A
service's specification is written in the DSL once there is one. Until then, a test written directly against
the framework's internal APIs can stand in for it.

**Definition of done.** A framework feature is complete when the corpus has at least one service that
needs the feature. The framework must pass that service's correct version and catch every planted bug in it.
New features add corpus entries in the same change.

**Tracked metrics.** These are reported on every CI run:

- planted bugs caught, as a share of all planted bugs;
- test cases executed before detection;
- size of the shrunk failing case compared with the known minimal case;
- false alarms on correct versions. Any false alarm is treated as a framework bug.

Initial corpus coverage should include at least: a stateful store (models, invariants), a service that
depends on time (clock control), a service that calls an external host (mocks, network effects), a service
that writes files and uses memory (file effects, resource bounds), and a GraphQL service (GraphQL adapter).

### Per component: independent oracles

- **PBT runtime.** Its own guarantees are stated as properties:
  - generated values stay inside the declared input space;
  - the same seed produces the same run;
  - replaying a recorded failure reproduces it;
  - shrinking finishes, its result still fails, and its result is locally minimal.

  These properties are tested with `proptest`, not with the framework's own runtime. Shrinking quality is
  compared against published benchmarks, such as the shrinking-challenge problems and ETNA, where useful.
- **Virtualization layer.** It is tested with a probe program that performs a generated script of actions
  and that is built for several runtimes. The actions include writing files, opening connections,
  allocating memory, reading the clock and calling a mocked service. The property is that the observed
  effects match the script. Resource measurements are checked against tolerance limits over repeated runs.
- **Protocol adapters.** They are tested with round-trip properties against reference servers, and by
  comparison with an established client.

Dogfooding (the framework testing its own components) may be added later as an extra check. It never
replaces the oracles above.

## Consequences

- Agents can check by themselves whether a feature works. Done means corpus entries pass, not a
  judgement call.
- Writing specifications for corpus services will show what the DSL must express before its syntax is
  decided.
- Building and maintaining the corpus is real work. Every feature now costs a reference service or a
  variant as well.
- Planted bugs only measure the kinds of bugs we thought to plant. The corpus should grow whenever a
  real-world miss is found.
- CI needs repeated runs to separate false alarms from measurement noise, which makes it slower.
- Two questions remain open, and are tracked in [`open-questions.md`](../open-questions.md): which languages
  and runtimes the reference services and probe program are built in, and which platform CI runs on.
