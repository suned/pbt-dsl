# 0046. Draw the system a specification describes as an interactive page

- **Status:** Proposed
- **Date:** 2026-11-08
- **Deciders:** project owner
- **Related:** [0014](0014-command-line-interface.md), [0017](0017-test-services-that-depend-on-other-services.md), [0021](0021-effects-in-the-dsl.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0041](0041-run-several-services-together.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [open questions: reporting](../open-questions.md#reporting), [DSL](../open-questions.md#dsl)

## Context

A specification of a system says a good deal about how the system is put together, though nobody wrote it
as a diagram:

- **the parts**: every `service`, its ports and its platform (a server, or a Lambda function with its URL
  and event sources, [ADR 0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md)), and every
  imitated `dependency` with its resources, such as queues
  ([ADR 0038](0038-imitated-infrastructure-in-the-dsl.md));
- **the wiring**: which service is given which other's address, through `{<service>.<port>}` and
  `{<dependency>}` in `command` and `env` ([ADR 0041](0041-run-several-services-together.md));
- **what enters the system**: each action's stimulus, the request it sends to which service's port, or the
  message it sends to or delivers from which queue;
- **what leaves it**: effect lines, such as a message a service sends to a queue, a call to a destination
  outside the system, or a file written ([ADR 0021](0021-effects-in-the-dsl.md)), and events heard on
  subscriptions;
- **the shapes**: the bodies requests carry and the patterns responses must match, built from `random`
  definitions and the model's state, whose types follow from how they are used.

One thing it deliberately does not say: **which service calls which**. ADR 0041 makes the traffic between
services run together not an effect; no line states it. A `{inventory.api}` in checkout's command says
checkout *can* reach inventory, not that it does, or when. The framework does see that traffic, since in a
VM it is the network between the services, and ADR 0041 has it record the calls.

A reader new to a system, or reviewing a specification an agent wrote, has to rebuild this picture from
the file. A drawing would help them check that the specification covers the system they have in mind: a
queue nobody delivers from, a port no action reaches, a service nothing calls.

## Options considered

1. **Where the picture comes from.**
   - (a) **The specification only.** Available from `pbt check`, without running anything. Between two
     services it can draw only what the specification refers to: wiring, and a queue one service is
     expected to send to and another receives from. Two services with no such reference have no edge,
     even if one calls the other.
   - (b) A run only: what the framework observed. Shows real calls, but only those the test cases made,
     and needs the services to run in VMs, where the framework is the network between them.
   - (c) Both, told apart: the specification's picture, with edges from a run laid over it when one is
     given. What the specification states and what a run happened to do are different claims, and the page
     should not blur them. Needs (b) first, and a way to hand a run's record to the page.
2. **What it produces.**
   - (a) A text format for an existing tool (Mermaid, Graphviz). Cheap, renders in a README, but static:
     a system of a few services, queues and dozens of actions is unreadable drawn all at once.
   - (b) **One self-contained HTML page**, opened from a file with no server and nothing fetched, on
     which a reader selects a service, port, queue or action and sees what touches it, and the shapes of
     what crosses each edge. Larger to build and to keep working.
   - (c) Both: the page, and a text export for documents.
3. **Where it lives.** (a) **A subcommand of `pbt`** ([ADR 0014](0014-command-line-interface.md)), since
   it needs the checked specification; or (b) a separate tool reading an
   exported model. A separate tool needs a stable export format, which is a commitment of its own.

## Decision

We will add, to `pbt`, a way to draw the system a specification describes as one self-contained,
interactive HTML page (2 b, 3 a), from the specification alone (1 a). It shows what can be inferred
statically: services, their platforms and ports, imitated dependencies and their resources, what each
action sends into the system and what its effect lines expect out of it, and the shapes of request and
response bodies.

A relationship between two services is drawn only where the specification refers to it: one service is
given the other's address in its `command` or `env`, or reaches it through a resource, such as a queue
one is expected to send to and the other receives from. Where there is no such reference, there is no
edge; the page does not guess.

Data from runs is left for later. Drawing what a run observed beside what the specification states (1 c)
can be added once services run together in VMs, and a text export (2 c) if it is asked for.

A further use, also later: **stepping through a test case on the same page.** A failure report is a
sequence of steps; laid over the system's picture, each step could highlight where its stimulus entered,
and show what every part held and did at that point: the request and the response, messages sent to
and delivered from each queue and what the queue held afterwards, the model's state, calls observed
between services, and the effects matched or missing. A reader would move forward and back through a
shrunk failure and see at which service and step it went wrong. This needs a run to record more than its
report prints today; it is recorded as an open question under reporting, not decided here.

Not decided here: the subcommand's name and flags, the page's layout, and how inferred shapes are
shown. Each is settled when it is built, in this
record's spirit, or by an ADR of its own if it fixes a format others depend on.

## Consequences

- The checker's understanding of a specification (which names refer to which services, ports, queues and
  resources, and the types it infers) has to be available as data, not only as diagnostics. That is
  useful beyond the page: to a language server, or to imitating a service from its specification
  ([ADR 0017](0017-test-services-that-depend-on-other-services.md)).
- The page shows only what the specification refers to. A service that finds another by a name baked
  into it rather than through `{<service>.<port>}`, or a dependency the specification does not declare,
  has no edge, and the page should say that it is a picture of the specification, not of the deployment.
  Writing the wiring into the specification is then the way to get the edge, which also lets the
  framework move the address.
- Wiring says a service can reach another, not that it does, or when. A label on the edge should not
  claim more.
- If the open question on expectations on traffic between services adds lines that state a call from one
  service to another, those become edges too, without changing this record.
- Adding observed calls later needs a run in VMs, where the framework is the network between the
  services and passes every connection from one to another; without isolation they talk to each other
  directly and the framework sees nothing.
- Bundling a page with its script and styles inline adds a front-end piece to a Rust project; it should
  stay small, with no build step that needs new tools beyond what `devbox.json` declares.
