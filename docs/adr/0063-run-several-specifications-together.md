# 0063. Run several specifications together

- **Status:** Accepted
- **Date:** 2026-11-28
- **Deciders:** project owner
- **Related:** [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0041](0041-run-several-services-together.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [0059](0059-keep-one-model-per-service-and-choose-per-run-how-each-runs.md),
  [0061](0061-imitate-a-service-from-its-real-specification.md),
  [0062](0062-read-a-delivered-message-and-address-an-imitated-service.md); open questions "How a
  dependency is played, if the run chooses", "Expectations on traffic between services", "Traffic through
  infrastructure between services"

## Context

A real system now has a specification for each of three services: link-service, legal-entity-service and
core-service. Each tests its service alone, and link-service's imitates the other two from theirs
(ADR 0061). What is missing is testing them against each other: the three running live, each still
checked against its own specification. The seams that no specification describes are found only that way:
configuration, a field one side renamed, an attribute one side needs. And so is the case where both
specifications are right about each other but the services are not.

ADR 0059 (proposed) sets the direction. Each piece of state has one model, in the specification of what
owns it, and each run chooses for each service whether it is tested, imitated or observed. It leaves the
mechanics to later records, and this is the one for running specifications together.

What exists to build on:

- **Several services in one specification** (ADR 0041), each in its own microVM, with the framework as the
  network between them. HTTP between them is carried and not stated.
- **A dependency imitated from its specification** (ADR 0031), with every service it reaches over HTTP at
  its own address (ADR 0061, ADR 0062). Its queues and buses join the run's by their names in AWS, and its
  consumers take what reaches them.
- **Delivery lines that read their message** (ADR 0062). A consumer takes what any producer put, and what
  no consumer takes is the producer's violation.
- **Each specification runs its own dependencies from images**, such as a DynamoDB Local with its setup's
  tables. All three of the real specifications run one at `dynamodb.test:8000`.

What running together has to settle:

- how a run is told which specifications run live, and what becomes of a dependency imitated from one of
  them;
- what a live specification does in the run: whether its actions are drawn, and whether what other
  services send it is checked;
- what happens to an action that plays a service that is in the run, such as link-service's
  specification putting legal-entity-service's `KycApproved`;
- what the specifications share: queues, buses and the dependencies they run from images;
- how reports name what belongs to which specification.

## Options considered

1. **How a run names its specifications.**
   - (a) **On the command line**, `pbt run link.pbt legal-entity.pbt core.pbt`. Every specification named
     runs live, and every other one a dependency names stays imitated. One sentence. A dependency imitated
     from a specification that is named runs live instead: `imitate "<file>"` says how a dependency is
     played unless the run runs it.
   - (b) A run file that lists the specifications and how each plays. It can say more, such as observed
     without being tested, but it is a second kind of file, and none of those choices is needed yet.
   - (c) A system specification that names the others. It is a third way to write a specification, and
     ADR 0059 keeps journeys for what spans services.
2. **What a live specification does.**
   - (a) **It is tested and observed.**
     - Its actions are drawn among all the run's actions, as one service's are among its own.
     - What another live service sends it is read back by the action whose request line reads it, as an
       imitation would read it (ADR 0031). The rule that holds applies to its model, and the answer the
       live service gives must be what that rule says.
     - What it does during the step is checked against all the lines of its actions that the step drew or
       observed.
   - (b) Observed only: its actions are not drawn, and it is driven only by the other services. It suits a
     service whose own entry points are someone else's, and it can be added as a choice later.
   - (c) Tested only: what other services send it is not checked, and it does not advance its model. Then
     `legal_entity.persons` could not be read, because nothing would say how it changed.
3. **An action that plays a service in the run**, such as link-service's `approve_kyc`, which puts the
   `KycApproved` that legal-entity-service puts in production.
   - (a) **It is still drawn.** A message has more than one possible producer, and each consumer handles
     whatever reaches it as its specification says. A consumer may then get messages the live producer
     would never send, which tests the consumer more widely, not wrongly.
   - (b) It is not drawn while the service it plays is in the run. Each such action would have to say whom
     it plays, which is new syntax, and a guess from the message's source would be wrong as often as right.
   - (c) It is drawn, and what it puts is checked against the producer's specification. That is right in
     principle (ADR 0059: the producer owns its messages), but it needs a producer's specification to say
     what it may send, which no line says today.
4. **What the specifications share.**
   - (a) **What has one name in production is one thing in the run.** Queues and buses join by their names
     in AWS, as ADR 0061 decides for imitations. Dependencies run from images join by their address. One
     image at one address is one dependency, every specification's `setup` runs against it in the order
     the specifications are named, and two images at one address are a mistake in the specifications.
   - (b) Each specification keeps its own dependencies, at addresses the framework moves apart. Services
     that share a database in production would not share it in the run.
5. **Names.**
   - (a) **Each specification's names are its own**, and a report puts the specification's name before
     what belongs to it, as `legal-entity: create_person`. A specification is named after its file without
     `.pbt`. Its services, states and dependencies are resolved within it, so two may each have an `api`.
     A dependency that runs live is reached where the live service is: link-service's `{legal_entity}`
     reaches legal-entity-service's `public`.
   - (b) One namespace for the run, where two specifications that both name a service `api` are a mistake.
     That is simpler to report, but specifications written apart would collide.

## Decision

1a, 2a, 3a, 4a, 5a. Observing a service without testing it (2b) and checking what a stand-in producer puts
against the real producer's specification (3c) stay open.

- **A run names its specifications.** `pbt run <file> <file> …` runs every specification it names live, in
  one test case.
  - Each dependency imitated from one of them runs live instead.
  - Every other dependency is imitated, as its block says.
  - A run of one specification is today's.
- **A live specification is tested and observed.** Its actions are drawn among the run's. What another
  live service sends it is read back by its actions as an imitation would read it. The rule that holds
  applies to its model, and the live answer must be what the rule says. A request no action reads is the
  sender's violation, as it is against an imitation.
- **Its effects are checked across the step.** What a live service does during a step is checked against
  the lines of every one of its actions the step drew or observed, under the closed world of effects
  (ADR 0021), as a delivery's actions are checked together (ADR 0038).
- **What each specification reads of another**, such as `legal_entity.persons`, is the other's model as
  the step left it, whether that one is imitated or live.
- **An action that plays another service is still drawn**, whether or not that service is in the run.
- **What has one name in production is one thing in the run.**
  - Queues and buses join by their names in AWS (ADR 0061).
  - Dependencies run from images join by their address: one image at one address is one dependency, and
    each specification's `setup` runs against it in the order named. Two images at one address are a
    mistake in the specifications.
- **Names are each specification's own.** A report puts the specification's name, its file's name without
  `.pbt`, before each step and check that belongs to it.
- **A failure names the specification whose model it broke**:
  - link-service calling core-service with a body core-service's specification does not read is
    link-service's violation;
  - core-service answering otherwise than its specification says is core-service's.

## Consequences

- The three real specifications can run together, `pbt run link.pbt legal-entity.pbt core.pbt`, with no
  journey specification, once their consumers read their messages (below). Each checks its own service, and the traffic between them is checked
  against the receiver's specification.
- A specification's consumers must read their messages with patterns (ADR 0062) to take what a live
  producer puts. One that draws its messages `one of` a state its own actions fill cannot take them, and
  the run reports a mistake. link-service's `record` and `pay` are rewritten for that, as
  legal-entity-service's `create_person` was.
- A seam no specification describes, such as an attribute one side needs, fails the run at the step that
  crossed it, naming the service that broke the receiver's specification.
- The limit ADR 0059 names holds: a live service whose state changes by traffic the run does not see, such
  as work on a schedule, has a model that drifts from it. Such a service stays imitated in runs with
  others until that change is an action of its specification.
- A run of several specifications is deeper than a run of one. Each specification's actions compete for
  the test case's steps, so each one's deep rules are reached less often. The small runs per service
  remain the place for depth, and the runs together for the seams.
- `imitate "<file>"` keeps its meaning in a run of one, and the open question on how a dependency is
  played keeps the case of infrastructure: whether a run can play `imitate sqs` from a real queue.
- What waits, as records of their own:
  - observing a service without testing it;
  - checking a stand-in producer's messages against the real producer's specification;
  - choosing which version of a specification a consumer runs against across repositories;
  - delivering within the step between live services, which ADR 0041's open question on traffic through
    infrastructure keeps.
