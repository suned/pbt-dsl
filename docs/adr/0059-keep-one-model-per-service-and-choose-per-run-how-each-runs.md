# 0059. Keep one model per service and choose per run how each runs

- **Status:** Proposed
- **Date:** 2026-11-25
- **Deciders:** project owner
- **Related:** [0017](0017-test-services-that-depend-on-other-services.md),
  [0058](0058-search-the-model-for-a-path-to-each-rule.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md), [0041](0041-run-several-services-together.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md); open questions "Expectations on traffic
  between services", "Checking a third-party specification against a sandbox", "Faults of imitated
  infrastructure"

## Context

A system of several services can be tested two ways today:

- **A specification per service**, with each dependency imitated from its own specification (ADR 0017,
  ADR 0031). If B passes its specification, and A passes its own against everything B's allows, A works
  with any B that keeps the contract, not only with B as it behaves today.
- **One specification of the system**, with its services run together (ADR 0041). It describes the
  system at its edge, and the traffic between the services is not stated.

A specification of a real system's referral journey uses both: two of its services run live, a third is
imitated from its specification, and the infrastructure is imitated. Writing it showed what each way costs.

- **A system specification restates its services.** The referral specification describes how link-service
  records and pays a referral. A second journey through link-service would describe it again, and the
  copies would drift. Its failures name the system, not the service at fault.
- **A system specification is slow and deep.** Seconds per test case, and 500 test cases or more to reach
  its last rules on every seed (ADR 0056, ADR 0057, ADR 0058).
- **A specification per service has no place for what spans services**, such as a referral paid exactly
  once across the service that records it and the one that pays it. And an imitation is only as good as
  the specification it comes from: what no specification describes, such as configuration, a field one
  side renamed or a message attribute one side needs (core-service's task queue reads `taskName`), is
  found only when the services run together.

Three more facts bear on the choice.

- **Partners cannot be run.** Most incidents at the company behind the referral specification come from
  partners, such as corporate actions reported late, inconsistently or strangely. A partner can only be
  imitated, and the imitation is useful only as far as its specification describes what the partner
  does, which is more than its documentation says. Partners imitated from separate specifications
  disagree with each other unless something links them, which is one of the behaviours to test; partners
  run as sandboxes or fixtures agree.
- **Ownership follows services.** Whoever is responsible for a service is the natural author of its
  specification, though everyone works on every service.
- **Services depend on each other in cycles.** In the referral specification's system, link-service
  calls core-service to grant a referral's cash, and core-service's order events reach link-service
  through a bus and a queue. A cycle is synchronous when B calls A back before it answers A's call, and
  asynchronous when it goes through a queue, a bus or a webhook, later. ADR 0017's argument, that A works
  with any B that keeps B's contract, holds around a cycle for what each answer may be, since each
  service's answer depends only on what the other did before it. What must eventually happen depends on
  where a deadlock or a loop without end comes from:
  - **from the contracts**, when A's specification sends W only after B's Y and B's sends Y only after
    A's W: the specifications composed have it, and a search of the composed models finds it without
    running anything, as a model checker finds deadlocks (ADR 0058's search, over two specifications).
    An imitated run sees it too, if the imitation keeps to its specification: what it then never sends
    leaves an `eventually` line unmet when the test case settles (ADR 0052);
  - **from the implementations**, below what any specification describes: A calling B with its last
    connection while B calls A back before it answers, or a specification vaguer than its service about
    when it sends. No model has it, and only a run in which both services are live can show it.
- **Runs come in sizes.** Small runs for each change, larger ones nightly. Small runs want speed and
  failures that name one service; nightly runs can afford services run together.

The framework is meant for other organisations too. "Write one specification per service, your partners'
included, and choose how to run them" is a rule a newcomer can follow.

## Options considered

1. **A specification per service only.** Every dependency imitated. Fast, owned, failures name a service;
   no journey properties, and the seams between services untested.
2. **A system specification only.** Everything that can run, run. Tests the seams and the journeys;
   restates every service in every journey, slow, and partners still need imitating.
3. **Both, independently, as today.** Each way keeps its strength, and a service is described once per way
   it is tested.
4. **One model per service, and how each runs chosen per run.** A service's behaviour towards whoever
   calls it is described in exactly one specification, its own. In a run, each service is one of:
   - **tested**: driven by its own specification's actions, as today;
   - **imitated**: played by the framework from its specification, as ADR 0031 does;
   - **observed**: run live, with what reaches it from other services checked against its specification,
     as an imitation would answer it, and its real answer checked instead of made up.

   A specification of a journey keeps only what spans services: actions at the system's edge, and
   properties over what several services hold. Partners are always imitated.

## Decision

Option 4, proposed. The direction, not its syntax: each part below is decided by a record of its own.

- **One place per model.** A service's contract, its rules for what it answers and what it sends, lives in
  its own specification. A journey specification does not restate it.
- **How a service runs is the run's choice**, not the specification's: imitated in small runs, live and
  observed in larger ones, partners always imitated. Where the choice is written, on the command line or
  in a configuration of runs, is for the record that adds observing.
- **Observing is the third way a specification is used.** It reuses what imitating already does, matching
  a request to the action whose arguments it fits and keeping the model's state, and checks the live
  service's answer against what the specification allows. A request no action matches is a finding, as
  ADR 0017 already decides for imitation. Traffic between services stays unstated in a journey
  specification, as ADR 0041 decides; what checks it is the callee's own specification.
- **A partner's specification describes what the partner does**, including what its documentation does
  not promise: late, repeated, reordered or amended messages, and fields that come and go.
- **Cycles are allowed.** Two services' specifications may each name the other as a dependency. A run
  that tests A imitates B, and what B sends A is what B's specification sends, paired with A's
  specification as ADR 0031 already pairs a dependency's webhook: the two specifications must agree. A run
  in which both are live checks the traffic each way against the callee's specification. A deadlock or a
  loop without end that the contracts imply is a mistake in the specifications, for a search of the
  composed models to find before any service runs; one that comes from the implementations is found only
  by runs in which both services are live, which is one more reason the larger runs make them so.
- **Existing system specifications stay valid.** Nothing is removed. A specification that restates a
  service is the form to move away from once observing and composing exist.

### What follows, as separate records

- **Cycles in practice.** Loading two specifications that name each other without loading either twice;
  an imitation that calls the service back before it answers, which imitating cannot do today (it sends
  only at step boundaries, as a webhook); and a bound on how long a cycle may run in one step, so that a
  loop without end is a finding and not a hang. Starting services that each need the other joins the open
  question on services that must start in order.
- **Observing a live service against its specification.** Its semantics where a specification allows
  several answers, and what an observer does with traffic it cannot match.
- **Composing specifications**: a journey specification acting at the system's edge and reading the state
  of the services' specifications, to state properties across them. Public syntax.
- **Deviations an imitation can play**: faults and the late, repeated and amended messages above, which the
  open question on faults of imitated infrastructure already asks about for infrastructure.
- **Telling documented behaviour from observed behaviour** in a partner's specification, so that a team
  can see where a partner exceeds its contract.
- **Checking a specification against recorded traffic**: replaying a partner's real messages, or a
  service's, through its specification, so that each message it does not allow shows a gap to close.
  This joins the open question on checking a third-party specification against a sandbox.

## Consequences

- A service is described once, by whoever is responsible for it, and the same specification tests it,
  imitates it for its callers and checks it when it runs live.
- Small runs imitate every dependency: fast, and failures name a service. Larger runs make the services
  live: the seams are tested, and failures still name the service whose answer broke its contract.
- What spans services gets a place of its own, small enough to reach its deep rules in fewer test cases
  than a specification of the whole system needs, because each service's own run reaches its rules.
- Partners become the centre of what is imitated, which moves the records on deviations and on recorded
  traffic ahead of others.
- Until observing and composing exist, a journey across live services is still a system specification
  that restates them, as the referral specification does.
- A deadlock or an endless loop across a cycle that the specifications imply can be found from the
  specifications alone, by a search of the composed models, and as obligations left unmet in imitated
  runs. One that comes from how the services are built, below what their specifications describe, is
  found only when both run live.
- The work is large: observing, composing, choosing per run and deviations are each a record and an
  implementation.
