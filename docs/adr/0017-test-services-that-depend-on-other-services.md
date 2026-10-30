# 0017. Test services that depend on other services

- **Status:** Proposed
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0006](0006-layout-of-a-reference-corpus-entry.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0013](0013-run-configuration.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md), [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md),
  [0028](0028-generate-structured-and-invalid-input.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer)

## Context

Services are rarely alone. In a microservice architecture, service A fulfils its own specification only
by calling service B, which has a specification of its own. Today a specification describes one service
(ADR 0013), and nothing says what happens to the calls it makes to others. Three earlier records leave
this open:

- ADR 0013: "Several services that interact, each with its own image, fit either as one specification per
  service or as several `service` blocks in one specification", decided with the open question on stateful
  dependencies.
- ADR 0011 lists "definitions of mocked external services" as a later feature, and ADR 0012 sends calls a
  service makes to other services to that feature rather than to `expect`.
- ADR 0007's host-side network handling already records the SUT's outbound connections and "answers them
  from mocks", without saying where the answers come from.

A specification already holds what is needed to imitate the service it describes. Its model is the
service's state. Each action has a request built from its arguments, `when` rules that choose an outcome
from the model, the response that outcome expects, and `afterwards` lines that update the model. The
interpreter uses this to predict a service's replies. Run the other way round, it could give them:
receive a request, find the action it belongs to, choose the rule, build a response the `expect` line
accepts, and apply the update.

Many dependencies are not the team's own services but third-party APIs, and they show what a mock has to
do beyond answering a request:

- **A payment provider** (Stripe) keeps state (customers, payment intents) and reports outcomes later, in
  a signed webhook that may arrive late, twice or out of order.
- **A broker** (Alpaca) accepts orders that fill later, in parts or not at all, only while the market is
  open, and reports fills through a stream that stays open across requests, or through polling.
- **Product analytics** (PostHog) takes events and nothing depends on its answer. What matters is that the
  service keeps working when it is slow or down, and that its requests do not have to be expected one by
  one under ADR 0021's closed world.
- **Many more** that are called for one or two operations and need only a plausible answer.

The bugs a service has in its use of such APIs are mostly in the behaviour the API is allowed but rarely
shows in a sandbox: a webhook delivered twice, an update that arrives after a later one, a request that
timed out after the provider applied it, a fill in two parts.

## Options considered

1. **One specification per service, with mocks written in A's specification** (ADR 0011's mocked external
   services as a construct of their own). Cheap to run, and A is tested alone. But a mock is a second,
   unchecked description of B: nothing tells the reviewer when it drifts from what B does, and every
   service that depends on B writes its own.
2. **Run the services together.** A specification declares several services, each started from its own
   image as ADR 0013 describes, and A reaches the real B. Tests what will be deployed, including what no
   specification describes (a shared database, timing, headers nobody checks). And it is the only option
   for a dependency that has no specification, such as a database or a queue. But every test case pays a
   restore for each service, a failure must be traced to one of them, any nondeterminism in B makes A's
   failures harder to replay, and A is tested only against the behaviour B has today, not everything B
   is allowed to do.
3. **Imitate B from B's own specification.** When A is tested, B is not run. The framework answers A's
   calls to B by interpreting B's specification as a stateful fake. B's specification is itself tested
   against B, so the fake cannot drift unnoticed, and it is written once for every service that depends on
   B. But it covers only what B's specification describes, and the specification must be one that can be
   run the other way round (see below).
4. **Both 2 and 3**, each where it fits.

## Decision

Option 4, if accepted. A service's dependencies are either **run together** with it, or **imitated from
their specification**. Mocks written by hand (option 1) are not added; a dependency that has no
specification and cannot be run is given a specification, which also makes it reviewable.

### Imitating a dependency from its specification

The argument behind it is assume-guarantee reasoning. If B passes its specification, and A passes its own
against every behaviour B's specification allows, then A with the real B passes A's specification, as far
as B's specification describes B. This is stronger than running them together in one respect: A meets
behaviour B is allowed to have but does not have today.

What this decides:

- **The fake's free choices are draws from the choice sequence** (ADR 0008). Wherever B's specification
  leaves the response open, the fake chooses: the value of an `any` binding that satisfies its `where`
  condition (an id that is positive and not yet issued, not only the next one in order), a body when
  `expect` checks only the status, the parts of a response that `expect` does not check. Shrinking
  therefore also reduces B's behaviour, and a failure is reported with the simplest B behaviour that
  breaks A. The choice of rule is not free: `when` rules depend only on the model and the arguments.
- **Replay needs nothing more.** The fake's answers come from the seed and the choice sequence, so a
  failure that involves B replays exactly. This answers the replay question for dependencies that are
  imitated; it stays open for those that are run.
- **A request that B's specification does not describe is a finding of its own**: "A used B outside its
  specification", reported with the shrunk case. The fake does not invent an answer. This covers a request
  that matches no action, and one whose arguments lie outside what B's specification ever tests B with,
  since B's passing says nothing about those.
- **Only specifications that can be run the other way round can be imitated.** The fake must recover an
  action and its arguments from a request: a path built by interpolating arguments, and a body whose
  fields are arguments, can be read back; an argument that appears only inside a computation cannot. When
  two actions could have sent the same request, the fake must be able to tell them apart. The checker
  reports, for a specification used as a fake, every action it cannot recover, before anything runs.
- **B's model is visible to A's specification.** A's specification may set up B's state by applying B's
  actions to the fake directly, without a request (an account must exist before A can charge it), and may
  state what B's state must be after A's actions (A's checkout lowers B's stock). How this is written is
  part of the syntax decision.
- **The fake reads what B's protocol carries outside the body.** An idempotency key in a header decides
  whether a request creates something or replays an earlier answer, so the fake must read request
  headers, and A's specification may need to state them (the open question on answers to the service's
  requests).
- **The fake is sequential.** It applies one request at a time, as the model does. Concurrent calls from
  A are serialised in the order they arrive, which is recorded.

### Third-party dependencies

The assume-guarantee argument needs B's specification to be tested against B. For a third-party API it
can be only where the provider has a sandbox or a paper-trading account, and then only for what the
sandbox does. A specification of a third-party API is therefore a mock in the usual sense, and can drift.
It is still preferred to a mock written by hand: it describes the part of the API the team uses once, for
every service that calls it; it is reviewable as a specification; it states the provider's state and
contract rather than a list of canned answers, so the framework explores what the provider is allowed to
do; and it can be checked against the sandbox where there is one.

### What a dependency does without being asked

**A dependency's specification may contain actions that the dependency starts**: a request it sends to
the service (a webhook) or a message on a connection the service holds open (a stream event). Such an
action has conditions on the dependency's model, as any action has (a webhook for a payment that is
pending), and changes it.

- **When B is imitated**, the framework draws these actions as steps of A's test case, between A's
  requests, wherever their conditions hold, in the way an action that moves `now` changes the
  environment without a request ([ADR 0020](0020-time-in-the-dsl.md)). Their arguments are draws, as
  every free choice of the fake is, so the outcome a provider reports (succeeded, declined, partly
  filled) is explored and shrinks.
- **B's delivery contract is part of its specification.** A webhook that the provider delivers at least
  once may be delivered again; events that the provider does not order may arrive in any order. Each
  departure is a choice that shrinks towards delivered once, in order, as ADR 0025 does for
  infrastructure. The fake does not deliver what the contract rules out.
- **A's specification states what A does with it**: the response A must give and how A's model changes,
  as for a request A's specification sends itself. A response that B's contract treats as a failure (a
  webhook answered with a `5xx`) makes B deliver again, if its contract says so.
- **When B is tested itself**, the same actions are what B must do: requests B sends, checked as
  ADR 0021's effects. One specification thus states both what a test of B expects and what a fake of B
  may do.
- **Invalid deliveries are drawn too.** A webhook with a wrong signature, or one for an object B never
  created, is drawn as invalid input ([ADR 0028](0028-generate-structured-and-invalid-input.md)), and A
  must refuse it. Such a delivery is not drawn from B's model, so its ids are free text.
- **A's invariants may refer to B's model.** "At most one payment intent for each deposit" is a statement
  about B's state that A is responsible for, and is checked after every action as A's other invariants
  are ([ADR 0019](0019-check-invariants-after-every-action.md)).

A provider's protocol may need computations the model language does not have, such as an HMAC signature
over a webhook's body with a shared secret. Such functions are added to the model language as a provider
needs them.

### Faults

**A fault is a choice the framework makes when it answers a request to an imitated dependency**, within
what the dependency's specification allows. The faults to support first:

- no answer within the service's timeout;
- a refused or reset connection;
- an error status, such as a `5xx` or a `429` with a time to retry after;
- **the request applied, but the answer lost**: the fake applies the action to B's model and then
  answers with one of the faults above.

**A fault is chosen for each call, not for each action.** One of A's requests may make several calls to
B, such as a call and its retry, and each gets an answer of its own: the `deposits` entry's double charge
needs the first call applied and its answer lost, and the retry answered.

A missing answer costs real time: the service waits for its own timeout, which the framework does not
control, as ADR 0020's clock does not reach it. It is the most expensive fault to draw.

Faults shrink towards none, so a shrunk failure keeps only the faults it needs, and the report names
them. Since B's model is visible to A's specification, A's expected response can depend on whether B
applied the request; the last fault is what finds a retry that charges twice. Which faults a dependency
allows is stated once for it, not per action.

### Dependencies that are only allowed

A dependency may be declared **ignored**: every request to it is answered with a fixed success, and none
is expected or checked. This is for analytics, logging and similar destinations, and settles, for
requests sent, the part of the open question on allowances for effects that concerns them. Faults can
still be drawn for an ignored dependency, to check that the service does not depend on it.

### Small specifications

A dependency's specification may have **no state**: each request is then answered from its `when` rules
and `expect` lines alone. That is the lightweight mock for an API that is called for one or two
operations. A specification used as a fake describes only the part of B that A uses; nothing requires it
to describe all of B.

### Running services together

- **A specification may declare several services,** each with its own image and setup, as ADR 0013's
  `service` block describes one. Every action names the service it is sent to.
- **Each service runs in its own microVM** (ADR 0007). The host-side network handling routes one
  service's outbound connection to another's VM. All of them are saved together, once every service is
  ready, and restored together between test cases.
- **What a service can observe is only what it can request.** The specification checks B's state only
  through B's interface; it has no model of B beyond what it writes itself.

### Choosing between them

A specification chooses, for each dependency, whether to run it or imitate it. The same pair of
specifications can be used both ways: imitation in the inner loop, where it is fast and explores B's
allowed behaviour, and running together as a check that the specifications describe the real system.

What is **not** decided here, and gets its own ADR when the work starts:

- **The syntax**: how a specification names a dependency and refers to its specification, chooses between
  running and imitating it, applies a dependency's actions and refers to its model, and tells the service
  under test where its dependency is.
- **Faults when running together**: faults are decided above for imitated dependencies. For a dependency
  that is run, the framework controls only its network (ADR 0025), and which faults it can cause there is
  left to that work.
- **Queues**: messages exchanged through a broker rather than sent to a dependency, which ADR 0025 covers.
- **Protocols that keep a connection open**, such as a WebSocket stream of events. Actions that a
  dependency starts are decided above; sending them on an open connection needs an adapter that can
  (ADR 0026).

### Order of work

1. **A corpus entry first** (ADR 0004), now `corpus/deposits`: a deposit service that takes payments through a payment provider
   with webhooks, and sends product analytics. Both dependencies are imitated: the provider from a
   specification of the part of its API the service uses, the analytics as ignored. Its planted bugs show
   only in behaviour the provider is allowed but a sandbox rarely shows:
   - a duplicated webhook that credits the deposit twice;
   - a late webhook that moves a settled payment back to pending;
   - a webhook with a wrong signature that is accepted;
   - a retry, after a request that timed out once the provider had applied it, that charges twice;
   - a declined payment that is treated as paid;
   - a reliance on the provider issuing ids in order, which its specification does not promise;
   - a deposit that fails when analytics is down.

   ADR 0006's layout changes to allow an entry with a dependency's specification beside the service's.
2. **Imitation without isolation**: the fake listens on a host port and the service under test is told
   where it is, which works with `--no-isolation`. In a VM, the fake answers on the address the service
   uses, as the fixed `204` of ADR 0021 does now.
3. **Actions the dependency starts, and faults**, with the same entry.
4. **Running together**, once the VM runner can route between VMs, with an entry of two of the team's own
   services that has at least one bug seen only when they run together.

## Consequences

- Services that cooperate can each be specified and tested on their own, and a dependency's specification
  becomes a product of its own: other teams test against it without running the dependency.
- The checker gains a property it must report ("this specification can be imitated") and the interpreter
  a second direction. Specifications written to be imitated will favour requests built directly from
  arguments.
- Imitation is only as good as the dependency's specification. What it does not describe (headers,
  ordering under concurrency, a shared database) is caught only by running together, which is why both
  are kept.
- Running together multiplies the cost of each restore by the number of services, and raises questions
  the virtualization layer has not met: one clock across several VMs, and which VM a file effect belongs
  to in a report.
- Third-party specifications drift unless checked against a sandbox. The report of a failure that
  involves one should say that the behaviour came from a specification, not from the provider.
- One construct, an action the environment starts, covers webhooks, stream events and ADR 0025's
  deliveries from infrastructure, and is drawn and shrunk as moving the clock already is.
- If accepted: the open question on stateful dependencies is settled and removed, the open question on
  answers to the service's requests is settled for imitated dependencies, the part of the open question on
  allowances for effects that concerns requests is settled, and ADR 0011's mocked external services are
  replaced by imitation from a specification. New open questions: how far an imitated dependency's
  arguments may stray from what its specification tests it with before the guarantee no longer holds,
  which functions the model language needs for providers' protocols, and how a specification is checked
  against a provider's sandbox.
