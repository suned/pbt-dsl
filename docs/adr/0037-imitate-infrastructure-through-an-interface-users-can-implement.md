# 0037. Imitate infrastructure through an interface users can implement

- **Status:** Accepted; the declaration amended by [0038](0038-imitated-infrastructure-in-the-dsl.md) (operations that deliver to the service, binding slots), by [0047](0047-imitate-eventbridge-and-route-between-imitations.md) (forwards between imitations, handles numbered by the framework, observations that bind), and by [0078](0078-check-the-specification-s-model-for-invariants-it-breaks.md) (applying what a service observably did, and what it was done with, to an imitation)
- **Date:** 2026-10-31
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0017](0017-test-services-that-depend-on-other-services.md),
  [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md), [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md),
  [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md),
  [0028](0028-generate-structured-and-invalid-input.md), [0030](0030-resources-in-the-dsl.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer),
  [protocol adapters](../open-questions.md#protocol-adapters)

## Context

[ADR 0025](0025-control-the-service-s-infrastructure-within-its-contract.md) (proposed) makes every decision
a piece of infrastructure's contract leaves open a choice that shrinks towards good behaviour. It names
three ways to control infrastructure, and picks the second, **the framework imitates it**, for message
queues, with Amazon SQS first. It does not say what an imitation is, inside the framework, or who writes
one.

SQS will not be the last imitation. Services use SNS, EventBridge, Kinesis, Kafka, NATS, Redis streams,
RabbitMQ and brokers of their own, and the framework cannot ship all of them. Protocol adapters met the
same problem, and [ADR 0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md) and
[ADR 0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md) answered it: an adapter
is a codec that does no I/O of its own, declared to the framework as data, and HTTP and GraphQL are built
on the same interface a user's adapter would use. Infrastructure should get the same treatment, so that a
user can write an imitation of their own and use it in a test case as they would SQS.

An imitation differs from an adapter in four ways:

- **It has state**: queues, the messages in them, which messages are in flight and until when. The state
  lives for one test case.
- **It has a contract with room in it.** What an adapter returns is determined by its input. An imitation
  may deliver a message again, or not; return one message or three; fail a call before or after applying
  it. Each such decision must be a choice of the test case (ADR 0008), or replay and shrinking break.
- **It acts without being asked.** A long poll is answered when a message arrives, not when the request
  does; a message becomes visible again when its visibility timeout ends, on the service's clock (ADR 0020).
- **The specification uses it directly.** A test case sends messages to a queue as another service would,
  expects the messages the service sends, and states what holds of the queue's contents.

The corpus entry [`fulfilment`](../../corpus/fulfilment/SPEC.md) is the worked example. A warehouse built
on the AWS SDK for JavaScript v3 consumes orders from a standard queue and sends shipment requests to a
FIFO queue. Its eight bugs all pass the happy path, where each message is delivered once, alone and in
order, and every call succeeds:

- `duplicate-reserve`: a placement delivered twice takes its stock twice;
- `cancel-before-place`: a cancellation that arrives before its placement is dropped;
- `first-of-batch`: only the first message of a batch is applied, and all of them are deleted;
- `delete-before-send`: messages are deleted before they are applied, so a failed send loses the order's
  shipments;
- `failed-entries-ignored`: a `SendMessageBatch` answered `200` is taken as every entry sent, though some
  are listed in `Failed`;
- `skip-seen-messages`: a message delivered again after its visibility timeout is taken as a duplicate,
  though its first delivery failed;
- `content-dedup`: a deduplication id built from a shipment's contents makes the FIFO queue drop a second
  order's shipment;
- `poison-stops-consumer`: a body that is not JSON stops the consumer.

To find them, the framework must deliver again, reorder, batch, fail calls and entries, expire visibility
on the service's clock and deduplicate as a FIFO queue does, each as a choice, and must know when the
service has finished with what it was given.

## Options considered

1. **Write each piece of infrastructure's contract as a specification** and imitate it as
   [ADR 0031](0031-imitated-dependencies-in-the-dsl.md) imitates a payment provider. One mechanism for
   dependencies and infrastructure, and users already know the language. But SQS's protocol needs what the
   model language does not have and should not grow (ADR 0026's reason against protocols in the DSL):
   receipt handles, per-entry results of a batch, checksums of bodies, a request held open until a message
   arrives, timers per message. And an imitation is generic over resources the user declares (any number of
   queues, each with its own attributes), where a specification describes one service. ADR 0025 also
   separates the two on purpose: an imitated dependency's contract is a specification's, infrastructure's
   is the framework's.
2. **Run an existing emulator** (ElasticMQ, LocalStack) and control it from outside, ADR 0025's third way.
   Cheap, but its decisions are its own: it delivers once and in order, as real SQS on a quiet day does, so
   none of `fulfilment`'s bugs is found except by luck, and what it does depends on timing, so failures do
   not replay. Kept as the check of an imitation (below), not as the imitation.
3. **Imitations in Rust that own their I/O, clock and randomness.** Simple to write, but they decide when
   a long poll ends, read the wall clock and draw their own departures, so a failure cannot be replayed or
   shrunk. ADR 0026 rejected the same for adapters.
4. **Imitations in Rust as deterministic state machines, behind one interface declared as data.** The
   framework owns the connections, the clock and every choice; the imitation holds the state, implements
   the contract, and asks the framework whenever the contract leaves something open.

How users write their own:

- (a) **Only the framework writes imitations.** Users wait, or fall back to the third way.
- (b) **The interface is public, and the framework's own imitations use nothing else.** SQS is written in a
  crate of its own against the same interface a user's imitation would be, so the interface is proven to
  be enough by the imitation the project depends on most.

## Decision

Option 4 with (b), if accepted. An **imitation** is a component that plays one kind of infrastructure for
the service. One is written in Rust, behind an interface that is public and data-only, and the framework
drives it. SQS is the first, written as a user's would be.

### What an imitation is

- **It speaks its protocol through an adapter.** An imitation never sees bytes. It is layered on a
  protocol adapter's server direction (ADR 0026) as GraphQL is on HTTP's client direction (ADR 0032): the
  adapter decodes each request the service sends into fields, and encodes the imitation's answer. SQS is
  layered on HTTP and reads the operation from `X-Amz-Target` and its parameters from the JSON body. An
  imitation of a binary protocol (Kafka, AMQP) names an adapter for it, which is written as any adapter is.
- **It holds the state of one test case**, as a value. Given the same requests, the same specification
  operations, the same times and the same choices, it gives the same answers. It does no I/O, reads no
  clock, draws no random values and starts no threads (as ADR 0026 requires of adapters).
- **It implements a contract, not one implementation's habits.** Whatever the contract leaves open, it
  asks the framework to choose. Whatever the contract rules out, it never does: a FIFO queue delivers in
  order within a group whatever is chosen. Limits the contract states (the number of entries in a batch,
  the size of a message) are enforced, and a request that breaks one is answered as the real
  infrastructure answers it.

### The interface

All of it data, as ADR 0032's is, so that a crate, a process or a WebAssembly component can provide it:

- **A declaration**:
  - its name, and the adapter it is layered on;
  - **resource kinds**, each with its settings, each setting with a type, a default, and whether it is
    required: for SQS, a queue, with its name, whether it is FIFO, its visibility timeout, delay, maximum
    message size, retention, content-based deduplication, deduplication scope, and a dead-letter queue with
    its maximum number of receives;
  - **operations** the specification may perform on it, with their fields and types: for SQS, sending a
    message to a queue as another producer would;
  - **observations** it reports, with their fields: what the service did to the infrastructure, which a
    specification may expect as effects (ADR 0021). For SQS: a message sent to a queue, with its body,
    group, deduplication id and attributes, and whether it was accepted or dropped as a duplicate; a
    message deleted; a message's visibility changed;
  - **state** the specification may read, with its shape: for SQS, the messages in each queue, whether
    each is visible, in flight or delayed, and how many times each has been received;
  - **choice points**, each with a name and a description of what its values mean, for the report.
- **Calls**, each given the current time on the service's clock:
  - **create**: given the resources and their settings, the initial state;
  - **handle**: given a decoded request from the service, an answer, or **held**, for a request the
    contract lets wait (a long poll), and any observations;
  - **perform**: given one of its operations, from the specification, its result and any observations;
  - **advance**: give the answers that are now due to held requests, and do anything else the contract
    lets happen without a request, such as a message becoming visible;
  - **next deadline**: the earliest time at which something changes by itself (a visibility timeout, a
    delay, the end of a wait), so the framework knows what moving the clock does;
  - **idle**: whether it has nothing left to do until time passes or someone acts. For SQS: no held
    request has a message it could be given, and no message the service received is waiting for its
    visibility to end.
- **Choices.** In each call, the imitation may ask the framework for a choice at one of its declared
  points, with a number of values. The framework draws it from the test case's choice sequence. Value 0 is
  always the well-behaved one (ADR 0025): delivered once, in order, one message, at once, no fault. A
  shrunk failure therefore keeps only the departures it needs, and the report names each one through its
  point's description, such as "message 1 delivered again" or "entry 0 of `SendMessageBatch` failed".

### What the framework does with it

- **It owns the connections and the timing.** It accepts the service's connections, holds a held request
  open, and calls `advance` after every request it handles, every specification action, and every move of
  the clock. When a held request is answered is itself a choice where the contract allows it, as with a
  long poll that may end before its wait time.
- **A step ends when the service is idle against every imitation**: every imitation is `idle`, and every
  held request is the service waiting for more. This is how the framework knows that the service has
  finished with what it was given, without a bound in the specification. A bound on the time it may take
  is still ADR 0030's. Departures that need time to pass, such as delivery after a visibility timeout,
  happen when the specification or the framework moves the clock (ADR 0020), and the imitation's next
  deadline is a time worth moving it to.
- **It restores the state** between test cases by calling `create` again. The state lives on the host,
  not in the VM, so it costs nothing to restore and is the same with `--no-isolation`.
- **It routes the service to the imitation.** In a VM, the address the service is given (such as
  `sqs.test`) resolves to the imitation, as ADR 0021's destinations do. Without isolation, the imitation
  listens on a host port. Services find SQS by an endpoint they are configured with (current AWS SDKs read
  `AWS_ENDPOINT_URL_SQS`, as `fulfilment`'s does), so neither needs a change to the service's code or TLS.
- **A request the imitation does not implement is a finding of its own**: "the service used SQS outside
  what the imitation implements", with the operation, reported with the shrunk case. It is never answered
  with a made-up success, and is not a violation of the service's specification.

### Checking an imitation against the real thing

An imitation can be wrong about its contract in ways a test of the service would not show. The framework
gives every imitation a **conformance check**: it draws sequences of the imitation's operations and of the
requests its protocol carries, sends each sequence both to the imitation and to a real endpoint (an
emulator, or the real infrastructure in an account set aside for it), and checks that every answer the
real endpoint gives is one the imitation could have given under some choices. The real endpoint is not
controlled, so this checks that the imitation allows at least what the real thing does. It does not check
that the imitation allows nothing more. This is ADR 0025's third way, kept as the check of the second. A
user's imitation gets it without writing anything of its own.

### Who writes imitations

The interface is public, in a crate of its own, and the framework's imitations use only that crate: SQS
is not given access to the framework's internals. How the framework loads an imitation it does not ship is
the same question as for adapters (a crate built into a custom `pbt`, a separate process, or a WebAssembly
component), and is decided with it. The interface is data and calls on a value, so each of the three can
provide it.

### SQS first

The first imitation is Amazon SQS, as ADR 0025 proposes, over the AWS JSON 1.0 protocol that current AWS
SDKs use. It implements the part of SQS that client libraries use: `GetQueueUrl`, `SendMessage`,
`SendMessageBatch`, `ReceiveMessage`, `DeleteMessage`, `DeleteMessageBatch`, `ChangeMessageVisibility`,
`ChangeMessageVisibilityBatch` and `GetQueueAttributes`. It accepts any credentials and does not check
signatures. Its choices:

| Choice point | Values, from well-behaved |
|---|---|
| messages per receive | one, up to as many as are visible and asked for |
| which messages | the oldest visible, then any visible (standard queues only) |
| delivered again | no, or a message already deleted is delivered again (standard queues only) |
| end of a long poll | when a message is visible, or when its wait time ends with none |
| fault per call | none; no answer; connection closed; a `5xx` status; each of these after applying |
| entry failure | none, or entries of a batch listed in `Failed` |

A FIFO queue's order within a group, and its deduplication within five minutes in the scope its settings
give, are enforced, not chosen. Visibility timeouts, delays and dead-letter redrive follow the service's
clock. SNS topics come next, in an ADR of their own: current SDKs still speak SNS's older query protocol,
with XML answers.

### What a specification must be able to express

How it is written is left to an ADR of its own, with `fulfilment` as its worked example. It must be able
to:

- declare an imitation, where the service reaches it, and its resources with their settings;
- perform an imitation's operations as actions: send a message to the orders queue as another service
  would, with bodies drawn as any value is, including invalid ones (ADR 0028);
- expect an imitation's observations as effects of an action: the shipments the service sent, with their
  contents, and the messages it deleted;
- read an imitation's state in rules and invariants: the messages still in a queue, a message on a
  dead-letter queue;
- bound or rule out an imitation's choices for one specification, such as a test that assumes a queue
  never delivers twice, with the report saying so.

## Consequences

- Users can imitate infrastructure the framework does not ship, with the same control as SQS: every
  departure a choice, replayed and shrunk, and named in the report.
- The interface is proven by the framework's own SQS imitation, which uses nothing else.
- The project takes on an imitation per protocol, and each can be wrong about its contract. The
  conformance check against a real endpoint catches the answers it does not allow, not the ones it allows
  and the real thing never gives.
- "Idle" gives queue-driven work an end, so a step that hands the service a message ends once the service
  has dealt with it, without a time bound. Work a service does in the background without any imitation
  being involved still has no such end (ADR 0027's open question).
- `fulfilment` needs no second service: the specification plays the producer of orders through the
  imitation's operations, and expects the shipments. Running two services that talk through a queue
  (ADR 0017) is not needed to find its bugs.
- Loading imitations the framework does not ship joins the open question on loading adapters, and makes it
  more pressing.
- If accepted with ADR 0025, the open question on message queues is settled, by SQS imitated as decided
  here. New open questions: where an imitation's resources come from when they are already described
  elsewhere, such as in Terraform (the open question on creating the infrastructure's resources), SQS's
  query protocol for older SDKs, and how a conformance check is run against real infrastructure in CI.
