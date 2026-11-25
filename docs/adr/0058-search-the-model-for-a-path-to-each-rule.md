# 0058. Search the model for a path to each rule

- **Status:** Proposed
- **Date:** 2026-11-25
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md),
  [0056](0056-report-which-rules-a-run-reached.md),
  [0057](0057-build-on-test-cases-that-reached-a-rule-first.md); open question "Weights and asked-for
  boundary values"

## Context

A specification is a model as well as a test: its states, its actions, the values their arguments are
drawn from, and for each action's rules what the state becomes. A run draws sequences of actions at
random, sends them to the services, and checks every answer against the model. Whether a rule is tested
depends on whether a random sequence reaches it.

ADR 0057 made that much likelier, by drawing only among the actions that can run and building on test
cases that reached a rule first. What it leaves, measured on the referral specification of a real system
and on the corpus:

- **How far a run gets depends on the seed.** Over four seeds of 200 test cases, two recorded and paid
  referrals and two recorded none. With 500, those two recorded 5 and 16, and one of them paid. A run
  gets deep only once one test case gets there and the others build on it.
- **A refusal is new too.** A signup through an excluded person's link is refused, a rule no test case
  had applied, so that test case is kept and built on, though nothing after it can record a referral.
- **What no rule tells apart is not steered towards.** Reading the grant between its recording and its
  payout was applied with one seed of six runs. `rooms`' `double-delivery` needs a viewer's second
  subscription to their own room, which applies the rule the first did; seed 0 did not find it in 3000
  test cases.
- **A rule that shows 0 is unlucky or dead**, and ADR 0056's report cannot say which. A rule no sequence
  can reach is a mistake in the specification.

None of this needs the services. Which sequence of actions reaches a rule is a question about the model,
and a search of the model can answer it without running anything.

### How other tools address it

Property-based testing tools choose among the commands whose precondition holds (QuickCheck's and
PropEr's state machines, Hedgehog, Hypothesis, proptest, fast-check), as ADR 0057 now does. For depth they
offer weights written by hand (`eqc_statem`'s `weight`, `frequency`), metrics the author names for the
search to maximise (targeted property-based testing in PropEr and Hypothesis), or a corpus of inputs kept
for new code coverage (Zest, Crowbar, HypoFuzz), which is what ADR 0057 does with rules in place of code.
Tools for model-based testing explore the model first: Spec Explorer explores a model program's states and
emits test sequences that cover it; Modelator takes traces that Apalache finds in a TLA+ or Quint model,
such as one that reaches a given state, and replays them against the implementation. The last is the
closest to what this ADR is about. Its experience is that traces from a model checker make good tests,
and that the hard part is turning the model's abstract values into concrete ones; a specification here is
the model and the test at once, which makes that part smaller.

## Options considered

1. **Nothing more.** More test cases, as the referral specification's numbers suggest 500 to 1000. Costs
   only time, but leaves rules that no rule-level novelty leads to, and dead rules unreported.
2. **Weights written in the specification.** Open already. Asks the author to know which actions are rare,
   and measured as not enough alone (ADR 0057).
3. **A measure the author names for the search to maximise**, as targeted property-based testing does.
   Reaches what no rule tells apart, if the author thinks of the measure. Public syntax, and a different
   measure for each kind of journey.
4. **Search the model for a path to each rule.** Before the run, a search of the model alone, without the
   services, finds for each rule the shortest sequence of actions that applies it, up to a depth. Each
   path found is replayed against the services as the start of test cases, as ADR 0057 replays a kept test
   case. Of how the model is searched:
   - (a) **By the interpreter itself, over explicit states.** Breadth-first, from the initial state, trying
     each action with each value its arguments can take, with each `random` definition cut to a few values
     (its fixed alternatives, and boundary values for numbers and text as ADR 0018 favours them). What the
     service chooses, such as an id or a subscription, is a fresh value that meets the expectation. One
     semantics, the interpreter's. The state space grows with the depth and the values kept, and finding
     how far it reaches is part of the work.
   - (b) **Translate the specification to TLA+** and ask TLC, or Apalache, which solves symbolically
     through an SMT solver, for a trace that applies the rule. Mature checkers, and a model the team can read
     and extend, with liveness properties among others. A second semantics to keep in step with every
     language ADR, a Java toolchain in devbox, and text and regular expressions cut to model values as in
     (a).
   - (c) **Encode the model for an SMT solver directly** (z3). Handles arithmetic over values, such as a
     balance equal to a price, which (a) only finds if the values it keeps include them. The largest of
     the three: an encoding of every construct of the language.
5. **Search the model's states, not its rules**, for novelty in ADR 0057. Would count `rooms`' second
   subscription as new. Undecided how coarse a state must be for the count to mean anything; it does not
   find dead rules.

## Decision

Proposed: 4a, to be prototyped on the referral specification before it is accepted, with two things
measured: whether the search finds a path to every rule of that specification within a depth of about 15
in seconds, and whether those paths, replayed against the live services, apply the rules the search says
they reach. 4b stays the route to a model the team reads, and 4c to arithmetic, should either be needed.

### Rules, if accepted

- **The search runs before the run**, over the specification and every dependency imitated from its
  specification, up to a depth and a time limit.
- **A path is replayed as the start of test cases**, through the same choices a test case records, and
  goes on at random, as with building on test cases (ADR 0057). Its steps do not count towards
  `--max-steps`.
- **A replayed path that does not apply its rule** against the services is reported. Either the services
  answered otherwise, which is a violation and reported as one, or the search's cut of the values differs
  from what a draw produces, which is a mistake of the search.
- **A rule no path reaches within the depth** is reported as such beside ADR 0056's counts, so that 0
  reads differently for a rule found unreachable and one not reached by chance.
- **Shrinking and the seed are unchanged.** A failure found from a path shrinks as any.

## Consequences

- Deep rules are reached on every seed, from the first test cases, and a rule no sequence reaches is
  found before any service runs.
- What no rule tells apart, such as `rooms`' second subscription, is still found only by chance; option 5
  or 3 would be needed for it.
- A run starts with a search whose cost grows with the specification. A specification with many actions or
  large maps may need a smaller depth, or the search turned off.
- The search must follow everything the interpreter does when no service answers: expectations that bind
  values, `one of` over the state, readiness, dependencies imitated from their specification. Where it
  cannot, as with a value only the service's answer supplies, the path stops there.
- Turning a path back into the choices a draw would make needs each draw able to produce a given value,
  which generators for text and regular expressions do not offer today.
