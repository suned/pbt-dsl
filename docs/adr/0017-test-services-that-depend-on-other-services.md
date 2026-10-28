# 0017. Test services that depend on other services

- **Status:** Proposed
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0006](0006-layout-of-a-reference-corpus-entry.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0013](0013-run-configuration.md), [0015](0015-syntax-of-the-dsl-version-2.md),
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
- **The fake is sequential.** It applies one request at a time, as the model does. Concurrent calls from
  A are serialised in the order they arrive, which is recorded.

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
- **Faults in a dependency**: timeouts, `5xx` responses, refused connections. A specification describes a
  service working correctly, so faults need a construct of their own, for both options.
- **Messages that are not requests**: queues, events and webhooks (ADR 0012's effects).

### Order of work

1. **A corpus entry first** (ADR 0004): a service that depends on the existing `accounts` entry, each with
   its specification, and planted bugs in how the dependent service uses `accounts`. At least one must show
   only for a behaviour `accounts` is allowed but does not have (it issues ids in order; its specification
   allows any unused positive id), and at least one only when the two run together. ADR 0006's layout
   changes to allow an entry that uses another.
2. **Imitation without isolation**: the fake listens on a host port and the service under test is told
   where it is, which works with `--no-isolation` before ADR 0007's network handling exists.
3. **Running together**, once the VM runner can route between VMs.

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
- If accepted: the open question on stateful dependencies is settled and removed, and ADR 0011's mocked
  external services are replaced by imitation from a specification. New open questions: faults in
  dependencies, asynchronous messages between services, and how far an imitated dependency's arguments may
  stray from what its specification tests it with before the guarantee no longer holds.
