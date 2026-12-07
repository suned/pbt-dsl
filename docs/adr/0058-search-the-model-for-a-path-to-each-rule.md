# 0058. Search the model for a path to each rule

- **Status:** Accepted; amended by [0078](0078-check-the-specification-s-model-for-invariants-it-breaks.md) (the search plays the imitations of the dependencies, and draws up to 20,000 sequences with no time limit, stopping once every rule has a path)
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
for new code coverage (Zest, Crowbar, HypoFuzz, and FuzzChick for QuickChick, which reports finding
bugs behind a sparse precondition within minutes), which is what ADR 0057 does with rules in place of code.
None of them searches the state machine's model before the run, as far as this record found.

Tools for model-based testing do, and use the paths found as the tests:

- **Spec Explorer** explores a model program's states and emits test sequences that cover it.
- **GraphWalker** walks a graph model of the system with a generator and a stop condition: at random
  until a coverage goal or a named state is reached, or by A* along the shortest path to a named vertex
  or edge, and generators can follow one another (`a_star(edge_coverage(100)) random(time_duration(900))`).
  Its random walk to a goal and its A* are 4d and 4a below, side by side.
- **Modelator** takes traces that Apalache finds in a TLA+ or Quint model, such as one that reaches a
  given state, and replays them against the implementation. Its experience is that traces from a model
  checker make good tests, and that the hard part is turning the model's abstract values into concrete
  ones; a specification here is the model and the test at once, which makes that part smaller.

Fuzzing has the closest form of using one search to seed another. **Driller** (NDSS 2016) runs AFL until
it stops finding new paths, then lets concolic execution find inputs that get past the check it is
stuck at, and hands them back to AFL to build on; on the DARPA Cyber Grand Challenge qualifying set it
found crashes in more programs than either alone. The search of the model below plays the concolic
engine's part, once, before the run, and ADR 0057's building on test cases plays AFL's.

What is less common here is the combination: paths from a search of the model do not become the tests, as
in model-based testing, but the start of random test cases that go on, are built on and shrink as any
(ADR 0008, 0057). A test case being its choice sequence, as in Hypothesis, is what lets a path be
replayed by steering the choices it draws.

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
   - (d) **By the interpreter itself, at random.** As (a), but sequences of actions are drawn at random,
     with each argument drawn by the run's own generators, and sequences that applied a rule first are
     built on, as ADR 0057 does. For each rule, the first sequence that applied it is then shortened by
     deleting steps while its last step still applies the rule. A path is kept as the choices each step's
     arguments drew, not as values, so no generator has to produce a given value. It does not promise the
     shortest path, nor prove a rule unreachable; a rule it finds no path to is only likely dead.
5. **Search the model's states, not its rules**, for novelty in ADR 0057. Would count `rooms`' second
   subscription as new. Undecided how coarse a state must be for the count to mean anything; it does not
   find dead rules.

## Measured with a prototype

4a was to be prototyped on the referral specification first. Breadth-first search does not get far there:
every sign-in adds a token and every signup an event, so the states grow with every step and the journey
to a paid referral is ten or eleven steps deep. The prototype searched as 4d instead, on the branch
`measure-search-strategies`, behind an experiment switch, and was measured beside two other ideas from the
open question:

- **pairs**: a test case is also new when it applies one rule right after another for the first time, so
  that ADR 0057 builds on it (a form of option 5).
- **rare**: a kept test case is built on in proportion to how rare its rarest rule is over the run so far,
  rather than uniformly, so that one that reached a refusal many others reach is built on less.

How the prototype searches and replays:

- **The model alone.** Each step applies the rule that holds, one of its alternatives, and its
  `afterwards` lines. Anything the service or a dependency chooses, an `any` in the response or a `new`
  handle, is a fresh value, or the value its condition says it equals. Effects, invariants and what
  dependencies imitated from their specification owe are left out, and a delivery may take any member
  of the state it is drawn from.
- **The search.** 20,000 sequences of up to 30 steps, then the shortening of 4d.
- **The replay.** A path is replayed in the first test cases that start afresh, deepest first, by steering
  the draws: each step's action and its arguments' choices, and 0, the simplest value, for every other
  draw until the path ends. For a delivery, the dependency's draws are found by simulating the delivery
  with a few candidate choices and keeping one that delivers what the step takes. What is drawn is
  recorded as any choice, so the test case replays and shrinks as any other. Unlike the rule below,
  the path's steps count towards `--max-steps`.

**The referral specification, against the live services**, 6 seeds of 300 test cases each. In each cell,
how many seeds applied the rule, and the median test case that first applied it:

| Rule | ADR 0057 | pairs | rare | pairs and rare | 4d |
|---|---|---|---|---|---|
| A referral recorded | 4/6, 82 | 6/6, 112 | 4/6, 128 | 4/6, 107 | 6/6, 1 |
| A signup for an account already referred | 2/6, 77 | 4/6, 122 | 2/6, 130 | 3/6, 68 | 6/6, 5 |
| Both legs paid | 3/6, 228 | 2/6, 90 | 3/6, 290 | 4/6, 202 | 6/6, 2 |
| The new account paid, its sharer excluded since | 2/6, 157 | 1/6, 111 | 2/6, 155 | 1/6, 249 | 5/6, 3 |
| A later buy, finding the referral paid | 4/6, 227 | 3/6, 122 | 4/6, 158 | 2/6, 109 | 6/6, 2 |
| The grant read after it was paid | 1/6, 200 | 1/6, 122 | 3/6, 107 | 1/6, 249 | 6/6, 2 |
| The grant read before it was paid | 1/6, 135 | 1/6, 143 | 2/6, 155 | 1/6, 145 | 6/6, 8 |

The search found a path to all 28 rules of the specification with every seed, in 3 to 8 seconds, the
longest eleven steps. Of the 168 paths replayed, 166 applied the rule the search said they reach; one
stopped when a delivery could not be steered, and with it seed 6 never paid a referral whose sharer was
excluded since; one, with seed 4, did not apply its rule, which a later test case applied. So no rule of
that specification is dead.

**The corpus**, `crates/pbt-dsl/tests/detection.rs`, 100 seeds of `kv-store` and `accounts`. The median
number of test cases before each bug was found:

| Bug | ADR 0057 | pairs | rare | 4d |
|---|---|---|---|---|
| kv empty-value-crash | 2 | 2 | 2 | 1 |
| kv delete-noop | 5 | 5 | 5 | 3 |
| kv stale-overwrite | 15 | 13 | 15 | 7 |
| kv size-overcount | 4 | 4 | 4 | 1 |
| acc zero-deposit | 10 | 10 | 10 | 10 |
| acc exact-withdraw | 83 | 73 | 73 | 4 |
| acc self-transfer | 41 | 51 | 36 | 4 |
| acc reused-id | 5 | 5 | 5 | 5 |
| acc thousands | 6 | 6 | 6 | 1 |

Every bug was found with every seed and shrunk to its minimal case with all four.

**`rooms`' `double-delivery`**, against the live service, seeds 0 to 5, up to 500 test cases. The test
cases before it was found, or `-` when it was not:

| | Seed 0 | 1 | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|---|
| ADR 0057 | 48 | 44 | 184 | 185 | 107 | - |
| pairs | 44 | 333 | 70 | 145 | - | - |
| rare | 29 | 2 | 4 | 37 | 311 | - |
| 4d | 1 | 8 | 110 | 7 | - | 203 |

Six seeds of a bug this rare are too few to tell the strategies apart. 4d cannot aim at it, since the
second subscription applies the rule the first did; its replayed paths only start test cases in states
where it is likelier.

What the measurements say: 4d reaches every rule of the referral specification within the first few test
cases, with every seed but one for one rule, whose replayed path stopped at a delivery it could not
steer, where every other strategy reaches its last rules with one to three seeds of six; and it finds two
of the corpus's slowest bugs ten to twenty times sooner. pairs makes no difference anywhere. rare makes
none on the referral specification or the corpus; on `rooms` it may help, which more seeds would tell.

### Measured with the implementation

Implemented as 4d, the search runs for every run, before the first test case, with the run's seed, and
replays each path once, in the first test cases that start afresh. Three things changed from the
prototype, for what the corpus showed:

- **Only the choices that pick a step are steered.** What the step draws while it runs, such as a
  dependency described by a specification answering, is drawn at random: with every draw at 0, `deposits`'
  provider drew the same value for an `any` until it gave up.
- **A rule that reads what a dependency answered during the step** (ADR 0031) is chosen at random among
  the action's rules in the model, which cannot know the answer.
- **The report names the actions the model could not follow**, such as `shop`'s `place`, whose
  `afterwards` lines read a dependency's prices, a state that changes only when the service calls the
  dependency. A rule after such an action may have no path in the model and still be reached by the run.
  A dependency's own rules are counted as before, not searched: they apply when the service calls the
  dependency, which no path chooses.

On the corpus, `crates/pbt-dsl/tests/detection.rs` finds every bug with every seed and shrinks every one
to its minimal case, with the medians of the prototype and somewhat more shrink attempts. Failures found
from a replayed path start with steps they do not need, and the search changes which test case finds a
bug first. The acceptance tests changed in six places:

- `referrals`' `poison-hangs` stopped shrinking at four steps where two suffice: deleting the first two
  leaves a delivery picking, by its position, a message no longer there. A shrinking pass that deletes a
  span and lowers by one a choice in one of the next few spans shrinks it to its minimal case again, in
  fewer attempts than before.
- `fulfilment`'s `content-dedup` stops at five or six steps where four suffice, `projects`'
  `assignee-email-leak` at three where two suffice, and `loyalty`'s `expiry-from-now`, in a VM, at eleven
  or twelve where seven suffice; all three are checked as caught without comparing their size with the
  minimal case, and the open question on shrinking routed deliveries records them.
- `fulfilment`'s `cancel-before-place` is found as its minimal case records it, the order's status read
  later (`response`), no longer first by the shipment its placement sends (ADR 0057).
- Two tests of the interpreter shrink to other cases of the same size.

## Decision

Proposed: 4d, measured above. 4a stays the way to prove a rule unreachable within a depth, should a
specification's states be small enough; 4b the route to a model the team reads, and 4c to arithmetic,
should either be needed. Options 3 and 5 stay open for what no rule tells apart, with rare to be measured
again on `rooms` with more seeds.

### Rules

- **The search runs before the run**, over the specification and every dependency imitated from its
  specification, up to a number of sequences and a time limit.
- **A path is replayed as the start of test cases**, through the same choices a test case records, and
  goes on at random, as with building on test cases (ADR 0057). Its steps do not count towards
  `--max-steps`.
- **A replayed path that does not apply its rule** against the services is reported. Either the services
  answered otherwise, which is a violation and reported as one, or the path needed something the model
  leaves out, which is a limit of the search.
- **A rule the search finds no path to** is reported as such beside ADR 0056's counts, so that 0 reads
  differently for a rule the model did not reach and one the run did not reach by chance.
- **Shrinking and the seed are unchanged.** A failure found from a path shrinks as any.

## Consequences

- Deep rules are reached on every seed, from the first test cases, and a rule no sequence reaches is
  likely found before any service runs, though a random search cannot prove it unreachable.
- What no rule tells apart, such as `rooms`' second subscription, is still found only by chance; option 5
  or 3 would be needed for it.
- A run starts with a search whose cost grows with the specification: 3 to 8 seconds for the referral
  specification's 13 actions, against minutes for the run itself. A larger specification may need fewer
  sequences, or the search turned off.
- The search must follow everything the interpreter does when no service answers: expectations that bind
  values, `one of` over the state, readiness, dependencies imitated from their specification. Where it
  cannot, as with a value only the service's answer supplies, the path stops there.
- A path is kept as the choices its arguments drew, so no generator needs to produce a given value. A
  replay relies on what the model and the services hold being in the same order, since `one of` draws by
  position, and on the dependencies' simplest choices delivering what the path takes.
- The model leaves out effects, invariants, readiness and what dependencies imitated from their
  specification owe. A path that needs them may not apply its rule when replayed, which the report shows.
