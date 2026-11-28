# 0059. Keep one model per service and choose per run how each runs

- **Status:** Proposed
- **Date:** 2026-11-25
- **Deciders:** project owner
- **Related:** [0017](0017-test-services-that-depend-on-other-services.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md), [0041](0041-run-several-services-together.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [0058](0058-search-the-model-for-a-path-to-each-rule.md); open questions "Expectations on traffic
  between services", "Traffic through infrastructure between services", "Data owned by other services",
  "Checking a third-party specification against a sandbox", "Faults of imitated infrastructure"

## Context

A system of several services can be tested two ways today:

- **A specification per service**, with each dependency imitated from its own specification (ADR 0017,
  ADR 0031). If B passes its specification, and A passes its own against everything B's allows, A works
  with any B that keeps the contract, not only with B as it behaves today.
- **One specification of the system**, with its services run together (ADR 0041). It describes the
  system at its edge, and the traffic between the services is not stated.

A specification of a real system's referral journey uses both: two of its services run live, a third is
imitated from its specification, and the infrastructure is imitated. Writing it showed what each way costs:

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
- **"A service" is not one process.** link-service is two functions, its API and its consumer of other
  services' events, which share its tables. The referral specification declares them as two services.
  Two models of the same tables would drift as two journeys do.
- **Messages have no owner.** link-service's consumer reads events other services put on a bus. Today the
  consumer's specification drives each delivery and states each event's contents, and the producer's
  states each put as an effect, so an event with three consumers is described four times.

And:

- **Contracts change, and services are deployed one at a time.** When B's contract changes, A's runs
  against B's imitation break only when A's runs next run. Consumer-driven contract tools (Pact) exist for
  this: a provider checks, before it is deployed, that it still meets what its consumers need.
- **Partners cannot be run.** Most incidents at the company behind the referral specification come from
  partners, such as corporate actions reported late, inconsistently or strangely. A partner can only be
  imitated, and the imitation is useful only as far as its specification describes what the partner
  does, which is more than its documentation says.
- **Services depend on each other in cycles.** link-service calls core-service to grant a referral's
  cash, and core-service's order events reach link-service.
- **Runs come in sizes.** Small runs for each change, larger ones nightly. Small runs want speed and
  failures that name one service; nightly runs can afford services run together.

The framework is meant for other organisations too, so the rule must be one a newcomer can follow.

## Options considered

1. **How models and runs relate.**
   - (a) A specification per service only, every dependency imitated. Fast, owned, failures name a
     service; no journey properties, and the seams untested.
   - (b) A system specification only, everything that can run, run. Tests the seams and the journeys;
     restates every service in every journey, slow, and partners still need imitating.
   - (c) Both, independently, as today. A service is described once per way it is tested.
   - (d) **One model per service, and how each runs chosen per run.** In a run, each service is
     **tested** (driven by its own specification's actions), **imitated** (played from its specification,
     ADR 0031) or **observed** (run live, with what reaches it from other services checked against its
     specification as an imitation would answer it, and its real answer checked instead of made up). A
     specification of a journey keeps only what spans services.
2. **What "a service" is, for a model.**
   - (a) A process or a function: what a `service` block runs. Two functions over one store get two
     models.
   - (b) **Whatever owns a piece of state**, with every way in to it: its API, its consumers of messages,
     its scheduled work. One model per store, whatever runs over it.
   - (c) A team. Ownership changes more often than the system does.
3. **Who owns a message sent between services**, through a queue, a bus or a webhook.
   - (a) **Its producer.** The producer's specification states what it may send; each consumer's states
     what it does with what it gets. The two must agree, as ADR 0031 already requires for a dependency's
     webhook.
   - (b) Each consumer, as today. A message with several consumers is described once per consumer.
   - (c) A schema registry beside the specifications. A second place for a contract.
4. **When a contract changes.**
   - (a) Nothing more: each service's runs find it when they next run.
   - (b) **The runs of its consumers run against the changed specification**, before the change is
     merged: a small run of each service that imitates the one that changed.
   - (c) Consumer-driven contracts: each consumer writes what it needs of a provider, and the provider is
     checked against every consumer's needs. A second kind of specification beside the provider's, which
     the provider's, imitated, already gives each consumer to run against.

## Decision

1d, 2b, 3a, 4b, proposed. In one sentence: **each piece of state has one model, in the specification of
what owns it, which also owns the messages it sends; a change to that specification is checked by its
consumers' runs; and each run chooses, for each service, whether it is tested, imitated or observed.** The
direction, not its syntax: observing, composing and choosing per run are each a record of their own.

- **One model per owner of state.** A service's specification covers every way in to the state it owns:
  link-service's API and its consumer of events are one specification, though they run as two functions.
  A journey specification does not restate it.
- **The producer owns its messages.** What a message may contain is stated once, in its producer's
  specification. A consumer's specification states what the consumer does with each, and must agree with
  the producer's. A message from a partner is the partner's specification's.
- **A changed contract is checked by its consumers.** When a specification changes, the small runs of the
  services that depend on it run against the changed one, imitated, before the change is merged. Where the
  specifications live in one repository, they are read at the same commit; which version a consumer runs
  against across repositories is for the record on choosing per run.
- **How a service runs is the run's choice**, not the specification's: imitated in small runs, live and
  observed in larger ones, partners always imitated. A specification of the system at its edge
  (ADR 0041) is what a journey specification is; it acts at the edge, such as a GraphQL layer, and reads
  what the services' specifications hold to state what spans them.
- **Existing system specifications stay valid.** Nothing is removed. One that restates a service is the
  form to move away from once observing and composing exist.

### Limit: what observing cannot see

An observed service's model advances only on the traffic the observer sees. Whatever else changes the
service's state goes unseen: work on a schedule, a change made by hand, another service writing to its
store directly (the open question on data owned by other services). The model then disagrees with the
service, and what follows reads as the service breaking its contract. Observing suits a service whose
state changes only through the ways in its specification describes; a run must say which services it
cannot observe, and either test or imitate them instead, or bring the unseen change into the
specification as an action.

### What follows, as separate records

- **Observing a live service against its specification**: its semantics where a specification allows
  several answers, traffic it cannot match, and the limit above.
- **Composing specifications**: a journey specification acting at the system's edge and reading the state
  of the services' specifications. Public syntax.
- **Choosing per run**: where a run says how each service runs, and which version of a specification a
  consumer runs against.
- **Messages owned by their producer**: how a consumer's specification refers to a message its producer's
  states, in place of stating its contents again.
- **Cycles**: loading two specifications that name each other without loading either twice; an imitation
  that calls the service back before it answers, which imitating cannot do today (it sends only at step
  boundaries, as a webhook); and a bound on how long a cycle may run in one step.
- **Partners**: deviations an imitation can play (late, repeated, reordered and amended messages, and
  faults); telling documented behaviour from observed behaviour; and checking a specification against
  recorded traffic.

## Consequences

- A store is described once, by whoever is responsible for it, and the same specification tests what owns
  it, imitates it for its callers and checks it when it runs live.
- Small runs imitate every dependency: fast, and failures name a service. Larger runs make the services
  live: the seams are tested, and failures still name the service whose answer broke its contract.
- A change to a contract fails its consumers' runs before it is merged, not after the next deployment.
- What spans services gets a place of its own, small enough to reach its deep rules in fewer test cases
  than a specification of the whole system needs, because each service's own run reaches its rules.
- Partners become the centre of what is imitated: their specifications describe what they do, not what
  their documentation promises, and partners imitated from separate specifications disagree with each
  other unless something links them, which is one of the behaviours to test.
- Cycles are allowed: two specifications may each name the other. A deadlock or a loop without end that
  the contracts imply can be found from the specifications alone, by a search of the composed models
  (ADR 0058), and as `eventually` lines left unmet in imitated runs (ADR 0052). One that comes from how
  the services are built, below what their specifications describe, such as A calling B with its last
  connection while B calls A back before it answers, is found only when both run live.
- Until observing and composing exist, a journey across live services is still a system specification
  that restates them, as the referral specification does.
- The work is large: each follow-up above is a record and an implementation.
