# 0078. Check the specification's model for invariants it breaks

- **Status:** Accepted
- **Date:** 2026-12-03
- **Deciders:** project owner
- **Related:** [0019](0019-check-invariants-after-every-action.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md) (amended),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [0058](0058-search-the-model-for-a-path-to-each-rule.md) (amended),
  [0061](0061-imitate-a-service-from-its-real-specification.md); open questions "Checking a specification
  against itself" and "A search of the model that stops at a time limit"

## Context

A specification is a model as well as a test (ADR 0058). Its invariants (ADR 0019) state what must hold
after every action, and some of them read only values the specification computed, such as `accounts`'
`balances_add_up`. Such an invariant can only fail because the specification is wrong, yet today it fails
only once a service runs, as an `invariant` violation (exit code 1), which ADR 0019 named as a cost: "an
agent can tell from the exit code alone whether to fix the service, the specification or the setup" no
longer holds for it.

Three ways of checking a specification against itself, rather than a service against a specification,
have been asked for:

1. **Model checking**: run the specification's model with every answer one the specification allows, and
   check that its invariants hold. A failure is a mistake in the specification. What this record decides
   is a simulation of the model, which finds such failures but proves nothing (option 8).
2. **Mutating answers**: imitate the service from its specification, but now and then answer outside it,
   and expect the specification to notice.
3. **Mutating the specification**: change the specification, run the changed one against the original,
   and expect them to differ.

The first is the cheapest. ADR 0058 already searches the model alone, with no service, before every run.
As it stood, that search left out the invariants, and everything the service does around its responses:
what it puts on a bus or sends to a queue, its calls to dependencies described by a specification, and
what it was done with when a message was delivered. It took any member of a state for a delivery, and
chose at random among the rules that read a dependency's answer. That was enough for choosing where test
cases start, since the services correct the model's guesses when a path is replayed. For checking the
invariants it is not: a model whose bus never fills breaks `loyalty`'s `parcels_published` after one order, which no
correct service does.

The other two are recorded in the open question, with what makes them harder: an answer outside the
specification is, by definition, rejected by that same specification's check of it, so (2) only says
something when the answer is right by the step's `expect` line and wrong by what the model goes on to
believe, which is what changing the model (3) gives; and (3) needs a way to tell a mutant the specification
cannot see from one that is equivalent.

## Options considered

1. **Where the model is checked.**
   - (a) **In ADR 0058's search, after every step it takes.** No new search. As random as that search: it
     does not prove an invariant holds.
   - (b) A breadth-first search of the model's states up to a depth (ADR 0058's 4a). Exhaustive within its
     depth, if the states are few; ADR 0058 found they are not in a real specification.
   - (c) A translation to TLA+ or an SMT solver (ADR 0058's 4b and 4c). A second semantics to keep in step.
2. **What the model does around a step.**
   - (a) Leave it out, and do not judge an invariant that reads a dependency's state. Measured first: no
     false alarm, but `loyalty`'s and `deposits`' invariants, the ones about other services, go unchecked.
   - (b) **Keep the model a run keeps, with its imitations, and do to them what the step's lines say the
     service does**: route between them and deliver as a run does, send the step's calls and its own
     requests to the dependencies described by a specification, and apply its effect lines to the
     imitations. One model for the search and the run.
3. **How the model tells an imitation what the service did.** An imitation learns of it only from the
   service's own requests, such as SQS's `DeleteMessage`, which the model does not make.
   - (a) **Two methods on the imitation interface, each with a default that refuses**: apply what an
     observation reports, and apply the result fields the specification gives a delivery the service was
     done with. An imitation that does not implement them, or cannot apply a line, stops the search
     following the step, which costs coverage and never a false alarm.
   - (b) Perform the operation of the same name. SQS's `send` and EventBridge's `put` would do; Cognito's
     `update_user` has no operation, and a delivered message's `deleted` has nothing to apply it to, so
     every queue consumer would stop the search.
4. **When an `eventually` line happens.**
   - (a) At its step: a timing a correct service may choose, but only one.
   - (b) **At a step the search chooses**, its own or a later one. A line that binds a handle with `new`
     happens at its step, since its rule's `afterwards` lines read the handle.
5. **When it runs.** The search serves two ends that need different amounts of it: paths to the rules,
   which it stops finding after a few hundred sequences (measured below), and broken invariants, which
   it finds more of the longer it runs.
   - (a) Before the first test case of `pbt run`, where the search already runs, after the services are
     set up, since a setup program's outputs are part of the model. Measured first: it made the search of
     a specification with dependencies 1.5 to 16 times slower, and a run spent up to the time limit on it.
   - (b) In `pbt check` too, with no service set up. Adds the search to every check; the outputs of setup
     programs are not known, and steps that read them are not followed.
   - (c) **A command of its own, `pbt simulate`**, with no service set up, bounded by a number of
     sequences rather than a time, so that a seed repeats it. `pbt run`'s search no longer checks the
     invariants. The outputs of setup programs are not known, as in (b).
   - (d) In a thread beside `pbt run`'s test cases, which mostly wait for the services, stopping the run
     at a broken invariant. Keeps it in every run, at the cost of a run's result depending on how far the
     thread got.
6. **What a broken invariant is.**
   - (a) **A mistake in the specification** (exit code 2), reported with the shortest sequence of actions
     found that breaks it, the condition and the state it read.
   - (b) An `invariant` violation, as when a service runs. Keeps exit code 1 for something no service did.
7. **When `pbt run`'s search for paths stops.** ADR 0058 stops it at 20,000 sequences or ten seconds,
   so that the paths it finds depend on how fast and how loaded the machine is.
   - (a) As before.
   - (b) Once 1,000 sequences in a row find no rule it has not found, or at 20,000. Reproducible from the
     seed, and it finds the same paths as a search that runs on, as long as no rule comes after a longer
     run without one: on a referral specification of a real system, one did (measured below).
   - (c) **At 20,000 sequences, or once every rule has a path.** Reproducible, and it finds the same paths
     as a search that runs on, since the first path to each rule is the one kept. A specification with a
     rule the model never reaches takes all 20,000, which the search being faster (below) makes
     affordable.
8. **What the command is called.** Model checking usually means deciding exhaustively, or by a solver,
   that a model satisfies its safety and liveness properties; this command samples.
   - (a) `pbt model-check`, or (b) `pbt verify`: both claim a proof it does not give.
   - (c) `pbt explore`: claims nothing, but does not say what it does.
   - (d) **`pbt simulate`**: what TLC (`-simulate`) and Quint (`quint run`, its simulator) call checking
     invariants on random behaviours of a specification, as against verifying it.

## Decision

Proposed: 1a, 2b, 3a, 4b, 5c, 6a, 7c, 8d. This amends ADR 0037's interface and ADR 0058's bound on the
search.

### The search's model

- **The search keeps the model a run keeps**, with the imitations of the dependencies and the routing
  between them, and each step does what a service that meets the specification would:
  - what the dependencies hold for others is routed first, and a delivery is drawn from what the
    imitation holds, and taken by the action whose pattern it meets, as in a run (ADR 0047, 0062);
  - the step's own request to a dependency described by a specification, and every call its lines say the
    service sends one, go to the dependency's imitation, whose answer the patterns read; the rule is the
    one that holds with that answer, and of its alternatives, the first from the one the step drew whose
    lines the answers meet, as a run tells them apart by what it observed;
  - a value the service chooses that a dependency reads back as an argument is drawn from that
    argument's definition, while it meets the line's conditions, as a service that meets both sends;
  - what its lines say the service does to an imitated dependency is applied to the imitation, in the
    type each field has on the wire; what the service was done with is applied with the result fields the
    rule gives;
  - an `eventually` line's effect happens at a later step the search chooses, or at its own.
- **A step the model cannot follow stops its path**, and its action is reported as before (ADR 0058): an
  imitation that cannot apply a line, an answer no alternative's lines meet. A step whose own operation
  the imitation refuses, such as a message SQS cannot carry, is drawn again, as a run draws again.

### The imitation interface

- **`apply_observed`**: changes the state as a service would have that made an observation, with the
  fields the specification's line gives, and returns what its head binds. **`apply_handled`**: changes the
  state as a service would have that was done with something a delivery gave it, with the result fields
  the specification says it had. Both refuse by default.
- **SQS** applies a send as its `send`, and for a FIFO queue whose line gives no deduplication id, takes the
  body for it, as content-based deduplication does; a delivered message is received, and deleted unless
  the specification says it was not. **EventBridge** applies a put as its `put`; its deliveries go to
  functions, whose invocations the framework completes. **Cognito** does not implement them yet.

### The search for paths

- **`pbt run`'s search draws up to 20,000 sequences, and stops once every rule has a path**, with no time
  limit. It does not check the invariants.
- **A sequence that found a rule first is kept with the model where it ended**, and a later sequence that
  builds on it goes on from there rather than replaying it.
- **The model reads only the dependencies' states that the specification's expressions name**, rather
  than everything every imitation holds, after each step; a run's model too.
- **The search routes between the imitations in its model where they are**, rather than in a copy. A step
  whose own operation an imitation refuses leaves the model as routed at the start of the step.

### Simulating the model

- **`pbt simulate <specification>…`** searches each specification's model as `pbt run` does, with no
  service set up, for up to `--sequences` sequences (20,000 by default), with `--seed` to repeat a search
  (random when not given, and reported). After every step, every invariant is evaluated on the model's
  state, and the first that does not hold ends the search.
- **Its sequence is shortened** by deleting steps while it still breaks the same invariant, as a path to a
  rule is (ADR 0058).
- **A broken invariant is a mistake in the specification** (exit code 2), reported with the invariant, the
  steps, the condition and the state it read. A specification that breaks none is reported with the
  number of sequences and the time taken, and exit code 0.
- **A condition the model cannot evaluate is not judged** there; it is checked when a service runs.
- **It is a simulation, not model checking**: it draws random sequences of the model's own actions, with
  answers a service that meets the specification may give, and finds a sequence that breaks an invariant.
  Finding none does not prove the invariants always hold.

## Measured

With the implementation, `crates/pbt-dsl/tests/simulate.rs`, seeds 0 to 19:

- **`accounts` with a `transfer` that forgets to change `source`**: `balances_add_up` broken with every
  seed, in four or five steps.
- **`sessions` with a `refresh` that extends from the old expiry**: `within_lifetime` broken with every
  seed, in two steps.
- **`loyalty` with a `place` that puts `ParcelShipped` where the invariant reads `ParcelDispatched`**:
  `parcels_published` broken with every seed, after one `place`. With the effects left out (2a), the
  invariant was not judged; judged without them, it broke for the unchanged specification.
- **Every `.pbt` file of the corpus, nineteen, unchanged**: nothing broken, with seed 0 in the test and
  with seeds 0 to 19 when measured.

The search's reach, the rules it found a path to over seeds 0 to 2, against the search before this record,
on every corpus specification: the same everywhere but two.

- `checkout`: 8 of 8, where it found 6, and it follows `place`, which it could not: it now sends the
  reservation and the charge to the imitations, and draws the order id inventory accepts.
- `deposits`: 7 of 8, where it found 8. The rule it no longer finds is for both attempts to reach the
  provider failing, which only faults cause; no run injects them, and the search had found it only by
  choosing rules at random.

**What the search costs.** All 20,000 sequences, without the time limit, seed 0, in seconds, before this
record's model and with it: no slower for a specification without dependencies (`accounts` 1.3 and 1.4,
`orders` 11.1 and 6.2); for one with dependencies, 1.5 to 16 times slower, as the model now does what the
service does: `fulfilment` 7.5 and 9.9, `referrals` 4.4 and 6.3, `notices` 2.5 and 13.2, `loyalty` 7.2 and
32.6, `deposits` 6.5 and 41.6, `checkout` 0.7 and 11.7. Four changes brought it there from up to a hundred
times: the step changes the model where it is rather than a copy; the dependencies are routed once per
step; an index into a state, `in` and `for each` read the state where it is rather than a copy of it, which
every run's interpreter does too; and Cognito signs the same claims once.

**When the search stops finding paths.** On every corpus specification, seeds 0 to 2, the last rule the
search found a path to was found within 322 sequences, after at most 277 in a row that found none; the
rest of the 20,000 served only the invariants. On a referral specification of a real system (28 rules,
with imitated SQS, EventBridge, Cognito and an API gateway), its main payout rule was first found at
sequence 1483, 1927 and 262, after up to 1,425 sequences that found none: 7b would have missed it with two
seeds of three. Its link, legal-entity and core specifications, run together, found all 43 rules within
332 sequences.

**Making the search faster.** On that referral specification, the search spent 83% of its time converting
everything the SQS and EventBridge imitations held into the model's values after every step, though the
specification reads none of it, and most of the rest copying the imitations to route between them, the
bus's copy holding every event put on it. Reading only what the specification names, routing in place, and
keeping the end of each kept sequence rather than replaying it, all 20,000 sequences, seeds 0 to 2, in
seconds, before and after: referral 155–179 and 9.3–9.8; link 296–333 and 13; legal-entity 93–126 and 7.4;
core 17–22 and 3.3; the three together 13–14. On the corpus: 0.9 to 14, `deposits` 6.7 to 9 where it took
42, but for `deposits`' provider, 23 to 34. Each rule is found at the same sequence as before.
`pbt simulate`'s 20,000 sequences, before the last two changes, took 1 to 11 seconds on a corpus
specification without dependencies and up to 76 (`deposits`, seed 1) on one with them, and found nothing
broken on any.

**Shrinking.** The paths replayed change which test case finds a bug first. `fulfilment`'s bugs, over 10
seeds each, before and with this record: `cancel-before-place` caught 7 and 8, minimal 6 of 7 and 8 of 8;
`content-dedup` caught 10 and 9, within its ratchet 4 of 10 and 5 of 9; `duplicate-reserve` minimal 8 and
10 of 10; `first-of-batch` caught 8 and 9, minimal 8 of 8 and 7 of 9. With seed 0, `content-dedup` is first
found from a case that delivers the two orders one at a time, which shrinks to five steps at most (with
5000 runs), where its ratchet is four: the minimal case delivers them in one receive, and no pass moves a
send before a delivery.

Both mistakes in `accounts` and `sessions` are also found by a run against a correct service, as
`invariant` violations; `pbt simulate` finds them with no service. The steps a break shows are
shortened, but their values are not: `deposit "~108.0" 1343` where a run would shrink to `deposit 1 1`, and
a value the service chose and no dependency reads shows as the search's fresh value, `"~108.0"`.

## Consequences

- `pbt simulate` reports a specification whose actions break its own invariants, with a sequence of
  the model's own steps and exit code 2, with no service set up. That includes invariants over what the
  services put on a bus or in a queue, and over the state of a dependency described by a specification.
  `pbt run` does not check the model: a broken invariant it reaches is still an `invariant` violation,
  exit code 1, so running `pbt simulate` first tells the two apart.
- `pbt run`'s search is reproducible from its seed, whatever the machine and its load. It stops once every
  rule has a path, which on the corpus and the real system's specifications run together is within 2,000
  sequences. A specification with a rule the model never reaches takes all 20,000: up to 14 seconds on
  the corpus and on a real system's specification run alone. Stopping it earlier, once it stops finding
  rules, stays open, for want of data from more specifications of real systems.
- The rules the model never reached, measured, had three causes. `deposits`' needs faults, which no run
  draws yet: the search could draw them when they come (open question "Faults of imitated
  infrastructure"). `loyalty`'s rule for a parcel outside its order's parcels guards against what none of
  the specification's actions do: the carrier delivers only parcels an order dispatched. And three of the
  real system's link specification run alone need another specification beside it: an event another
  service puts, and a person only legal-entity's own actions register. Run together, all 43 rules have
  paths.
- Steps that read a setup program's outputs are not followed by `pbt simulate`, which sets nothing
  up.
- The paths ADR 0058 replays follow what the imitations hold, so a delivery replays what was put, and a
  rule after a dependency's answer is reached for that answer. Rules no run can reach without faults are
  reported as having no path in the model.
- An imitation written by a user is followed by the search only once it implements the two methods;
  until then, the search stops at its lines, as ADR 0058 reports. Cognito is the first of the framework's
  own to need them.
- What a dependency described by a specification owes (ADR 0052), such as a payment provider's webhooks,
  and a consumer of such a dependency taking what reached its queue (ADR 0061), are still left out of the
  search; a rule that needs them may have no path in the model.
- The number of sequences bounds the check. A broken invariant behind a path the random search does not
  find is still found by a run, as before.
- The values in a reported break are not shrunk. Shrinking them, as a test case's are (ADR 0008), would
  make the report read as a run's does.
- Mutating answers and mutating the specification stay in the open question.
- Exhaustive model checking, which would prove the invariants within a stated scope, waits until the model
  has concurrency, such as several functions running at once. Today a step is one atomic change, so the
  interleavings an exhaustive search is best at finding are few, and concurrency will change what a state
  of the model is. Every interleaving concurrency adds should be a choice the model draws, as deliveries
  and `eventually` lines are, so that the simulation covers it at once and an exhaustive search can later
  enumerate the same choices.
