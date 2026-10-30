# 0025. Control the service's infrastructure within its contract

- **Status:** Proposed
- **Date:** 2026-10-30
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0013](0013-run-configuration.md),
  [0017](0017-test-services-that-depend-on-other-services.md), [0019](0019-check-invariants-after-every-action.md),
  [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer),
  [PBT runtime](../open-questions.md#pbt-runtime)

## Context

Many bugs in networked services come not from the service's own code taken alone, but from how it uses
the infrastructure it is deployed on, under behaviour that infrastructure is allowed but rarely shows:

- **Replication.** A service runs as several replicas behind a load balancer, sharing a database. State
  kept in memory (a cache, sessions, rate limits, idempotency keys, an id counter) is assumed to be shared
  when it is not; a lock in one process does not exclude another; a scheduled job runs once per replica.
  Many of these need no concurrency at all, only a request that reaches a different replica than the one
  before it.
- **Message queues.** Two services communicate through a broker that delivers at least once, orders
  messages only per partition or not at all, and redelivers a message whose consumer did not acknowledge
  it in time. A consumer that is not idempotent, acknowledges before it processes, or assumes an update
  never arrives before its create, is correct for as long as the broker behaves well, which in a test it
  almost always does.
- **The network and the clock.** Delays, dropped connections, partitions, and clocks that differ between
  machines.

Formal modelling tools such as TLA+ find these bugs because the model states the environment as
nondeterministic within its guarantees: the checker tries the duplicate delivery because the contract
allows it, not because it is likely. Integration tests against real infrastructure rarely do, because
real infrastructure on a developer's machine is fast, ordered and reliable.

The framework already sits between the service and much of its environment. It sends every request
(ADR 0003), owns the VM's clock (ADR 0020) and its outbound network (ADR 0007, ADR 0021), and every value
it draws is a choice that shrinks (ADR 0008). ADR 0017 adds a second service, either run or imitated from
its specification. Several open questions (stateful dependencies, answers to the service's requests,
concurrency testing, more control of time) each touch part of this, and would otherwise be settled one
by one without a shared rule.

## Options considered

1. **Run real infrastructure only, and observe.** Realistic and cheap to add, but the infrastructure
   behaves as it usually does, so the bugs above are found only by luck, and runs that depend on its
   timing do not replay.
2. **Inject faults at random into real infrastructure** (chaos testing). Finds some of the bugs, but faults
   are coarse (cut a connection, kill a process, not "deliver message 3 twice"), not tied to the
   specification's model, and hard to shrink and replay.
3. **Treat every piece of infrastructure as a source of choices over what its contract allows**, controlled
   as precisely as the framework can, and shrinking towards well-behaved infrastructure.

## Decision

Option 3, if accepted.

### The principle

Each piece of infrastructure a service is tested with has a **contract**: what it guarantees, and so what
it may do. Wherever the framework controls a piece of infrastructure, each decision the contract leaves
open is a **choice** in the test case's choice sequence (ADR 0008):

| Infrastructure | Decisions the contract leaves open |
|---|---|
| Load balancer | which replica handles a request |
| Network | delay, order, dropped connections, partitions |
| Clock | an offset per machine, jumps |
| Message queue | when a message is delivered, duplicates, order outside its ordering guarantee, redelivery, which consumer receives it |
| Database | which earlier state an eventually consistent read returns, a conditional write that loses a race |
| Process | restart, losing what it held in memory; pause |

Every such choice **shrinks towards well-behaved infrastructure**: the first replica, delivered once, in
order, at once, no offset, no fault. A shrunk failure then keeps only the departures from good behaviour
that it needs, and the report names them, so that a failure reads as "the second delivery of this message
was processed" rather than as a flaky test.

The specification describes the logical system. A service run as several replicas is specified as one
service, and the correctness condition is that the deployment behaves as the specification says; the
model does not change because the deployment does.

### Three ways to control a piece of infrastructure

1. **The framework is the infrastructure.** The load balancer, the network between machines and the clock
   are the framework's own, so every decision is a choice. This is the most precise, and deterministic.
2. **The framework imitates the infrastructure.** It speaks the infrastructure's protocol itself (a
   message broker's, for example) and implements its contract, so that each decision is a choice. This is
   precise and deterministic, and tests against the contract rather than one implementation's habits. It
   costs one implementation per protocol, of the part of it that client libraries use. It differs from
   ADR 0017's imitation in that the contract is the framework's, not a specification's.
3. **The framework runs the real infrastructure and controls it from outside.** A database or broker runs
   from its own image, as ADR 0017 runs a service, and the framework controls only what surrounds it: its
   network, its clock, pausing and restarting it. This is realistic and cheap to add, but coarse, and the
   infrastructure's own nondeterminism makes failures harder to replay and shrink.

Where a piece of infrastructure can be had more than one way, the more precise way is preferred, and the
less precise kept as a check that the imitation matches the real thing, as ADR 0017 keeps running together
alongside imitation.

### The environment acts

Infrastructure that delivers a message, a dependency that sends a webhook
([ADR 0017](0017-test-services-that-depend-on-other-services.md)) and time that passes
([ADR 0020](0020-time-in-the-dsl.md)) are one thing: **the environment acts on the service without a
request from the specification**. Each is an action the framework draws between the specification's
requests, wherever the model allows it, with its departures from good behaviour as choices that shrink.
They are drawn, shrunk and reported by one mechanism, and the syntax for them should be one construct, not
one per kind of infrastructure.

### The first queue: SQS and SNS

The first message queue the framework imitates (the second way) is **Amazon SQS, with SNS topics that fan
out to queues**. It is what the first users' services use, and its protocol is small: HTTP with JSON
bodies, and a handful of operations that client libraries use (sending, receiving, deleting and changing
the visibility of messages on a queue; publishing to a topic). Every AWS SDK lets the endpoint be
overridden, so a service reaches the imitation without changes to its code and without TLS (the open
question on TLS to dependencies), and the framework already answers the service's name lookups
(ADR 0021).

Its contract, and so its choices:

- **A standard queue** delivers at least once and in no particular order: a message may be delivered
  again, and messages in any order.
- **A message received and not deleted** becomes visible again when its visibility timeout ends, measured
  on the service's clock, which the framework moves (ADR 0020). A consumer that is slower than the timeout
  sees its message delivered to another consumer.
- **A FIFO queue** delivers in order within a message group, and drops a message whose deduplication id was
  seen within five minutes. The imitation enforces these, and departs only where they leave room.
- **A topic** delivers each message to every queue subscribed to it, with the same choices on each.
- **Long polling**: a receive that finds nothing waits for a message or its wait time. The framework
  decides when the wait ends, as it decides delivery.

The imitation implements this contract, not the behaviour of one SQS region on one day, and tests the
service against everything the contract allows. Limits that SQS states (the size of a message, the number
of messages in a batch) are part of the contract and enforced.

### Databases

A database is run, not imitated, at first (the third way): **DynamoDB Local** from its own image, run with
the service as ADR 0017 runs a dependency. The framework controls its network and its clock, and restores
it with the service between test cases. Imitating DynamoDB (the second way) is what would make its
eventually consistent reads and its conditional writes choices, and is worth doing once a corpus entry
shows bugs there; the part of its API that client libraries use (queries, condition expressions, indexes)
is large.

### What the specification must be able to express

How each of these is written is left to later ADRs, one per kind of infrastructure, each with a corpus
entry first (ADR 0004):

- **The topology**: the services, how many replicas each runs, the infrastructure between them, and each
  piece's contract (such as a queue's delivery guarantee and ordering key). Where the topology is declared
  is open (below).
- **What a service hands to infrastructure**, such as a message it publishes, as an effect of the request
  that caused it (ADR 0021).
- **What infrastructure does to a service without a request**, such as delivering a message, as an action
  the framework chooses, in the way an action that moves `now` changes the environment without a request
  (ADR 0020). Pending messages are then part of the model, and deliveries, redeliveries and their
  consequences are checked like any other action.
- **What holds once the system has settled**: end-to-end statements ("after a checkout, stock is lower")
  that hold once every pending delivery has been made, rather than after each action as invariants are
  checked today (ADR 0019).

### Order of work

1. **SQS and SNS imitated by the framework**, with a corpus entry of two services that communicate through
   a topic and a queue, and bugs that show only under duplicate, late or reordered delivery, or a
   visibility timeout that ends before the consumer is done: a consumer that is not idempotent, one that
   deletes the message before it has processed it, one that assumes an update never arrives before its
   create. ADR 0017's dependencies come first, since the actions the environment starts are built there.
2. **DynamoDB Local run with the service**, once services can run together (ADR 0017).
3. **Replicas with routing as a choice.** Several processes of one service in one VM, sharing what the VM
   holds (a file, a database process), with each request routed to a replica the framework chooses. This
   needs no concurrency, and finds the bugs of state assumed shared.
4. **One VM per replica or service**, with clock offsets per machine, restarts and partitions.
5. **Real infrastructure controlled from outside**, as a check of the imitations and for infrastructure
   not imitated.

## Consequences

- A set of open questions gets one rule to be settled by: stateful dependencies, answers to the service's
  requests, concurrency testing and parts of more control of time. Each is still settled by its own ADR.
- Failures caused by infrastructure become deterministic, shrinkable and replayable when the
  infrastructure is the framework's or imitated by it.
- The framework takes on the implementation of infrastructure protocols, which is ongoing work, and an
  imitation can be wrong about its contract in ways the real infrastructure would not show. Running the
  real infrastructure (way 3) remains the check.
- Test cases cost more: several replicas or machines per test case multiply the cost of each restore, and
  so of shrinking.
- **Snapshots clone state that real replicas do not share.** Replicas restored from one saved state start
  with the same random-number state and so draw the same ids, which real replicas would not. Each replica
  needs fresh entropy after a restore, or a saved state of its own.
- Effects (ADR 0021) are collected from every machine, and each is reported with the machine that caused
  it. When requests overlap, effects can be attributed only to the requests together, not to one.
- If accepted, the open question on which queue protocol comes first is settled, by SQS and SNS. New
  open questions: where the topology is declared, how a specification states what holds once the system
  has settled, the contracts weaker than "behaves as one service" that some deployments intend (stale
  reads from a replica, sessions tied to one replica), and how queue, topic and table names are kept in
  step with a deployment described elsewhere, such as in Terraform.
