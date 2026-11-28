# 0061. Imitate a service from its real specification

- **Status:** Accepted
- **Date:** 2026-11-27
- **Deciders:** project owner
- **Related:** [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [0059](0059-keep-one-model-per-service-and-choose-per-run-how-each-runs.md)

## Context

ADR 0059 proposes one specification per service, used to test the service, to imitate it for the services
that call it, and to check it when it runs live. Three specifications of a real system were written to that
end: of link-service, legal-entity-service and core-service. Each tests its service alone, live, over its
own tables, and each passes 100 test cases or more. None of them can be imitated, so link-service's runs
still imitate the other two from stand-ins: second, imitation-only specifications that restate them.

Three things stand in the way, each a rule of ADR 0031 or a consequence of one:

1. **One service.** An imitated specification must have one `service` block. Each real one has two: an API,
   reached over HTTP, and a consumer of messages from a queue. ADR 0059 puts both in one specification,
   since they own the same tables.
2. **One port.** It must have one port. A function on the `lambda` platform has none: it is reached
   through a `url` (ADR 0043).
3. **Messages it did not put.** legal-entity-service learns of a person from `pluto.auth@UserCreated`,
   which link-service's specification puts when it runs. An imitation answers requests only, so an
   imitated legal-entity-service never learns of anyone, and every profile link-service asks for comes back
   empty. And even if the message reached it, its delivery action could not take it: a delivery goes to the
   action whose argument is drawn `one of` a state, and legal-entity-service's specification
   fills that state in its own action that puts the event. A message someone else put is in none of its
   states.

The third is the one that matters beyond imitation. ADR 0059 makes a message's producer its owner and has
each consumer state what it does with it. A consumer that can only handle what its own specification put
cannot do that, imitated or live.

## Options considered

1. **Which services of an imitated specification are imitated.**
   - (a) Its one service reached over HTTP answers requests, and its consumers consume (3 below). One
     address for the dependency, as now, and a specification with two services reached over HTTP, such as
     an API and an admin API over one store, cannot be imitated, though ADR 0059 makes it the natural
     specification of that service.
   - (b) **Every service reached over HTTP answers requests, each at an address of its own, and its
     consumers consume.** A request is matched against the actions of the service at the address it
     arrived at, whose request lines already name that service. What it costs is naming: two functions may
     both have `url public`, so a port's name alone no longer says which service is meant.
   - (c) One service only, as now. The stand-ins stay.
2. **A function's URL as the port.**
   - (a) **`url <name>` counts as its port**, as a `server` platform's ports do.
   - (b) Only specifications on the `server` platform can be imitated. The stand-ins stay.
3. **Messages to an imitated specification's consumers.**
   - (a) **Its consumers consume**: its own declarations of infrastructure, such as an EventBridge rule and
     the queue it targets, join the run's imitations, joined by the names the infrastructure knows them by
     (a bus called `event-bus` is one bus); what reaches one of its queues is delivered to the imitation
     as a choice of the test case at a step boundary, as a dependency's webhook is sent (ADR 0052), and
     never delivered is a choice too. The delivery action whose message it is applies its rule and its
     `afterwards` lines; its effect lines are not performed, as ADR 0031 decides for every imitated line.
   - (b) The calling specification delivers to the imitation itself, with an action that names the
     dependency's queue. It would state the dependency's insides in its user's specification.
   - (c) None. The imitation never learns of what reaches its consumers, and specifications keep stand-ins
     with the state they need.
4. **How a delivery action takes a message it did not put.**
   - (a) **The delivery line reads the message**: a pattern on what is delivered, with `any` to bind what
     the action needs, such as the user an event is about. A message goes to the action whose pattern it
     matches, as a request goes to the action whose request line reads it back (ADR 0031). An action may
     still draw its message `one of` a state, as today, for messages its own specification put.
   - (b) Expressions that read a handle's contents, such as its detail's fields. A message would still go
     to the action whose argument can be drawn as it, which a message no state holds cannot be.
   - (c) The producer's state, read by the consumer (`link.signups`). It ties each consumer to each
     producer's model, which is what ADR 0059's ownership of messages is meant to avoid.
5. **What else of an imitated specification is not used**: its images, `command`s, `setup`s and the
   dependencies it runs from an image, as now (ADR 0031). The infrastructure it imitates is used only as
   3a says.

## Decision

1b, 2a, 3a, 4a, 5. This amends ADR 0031's rule that an imitated specification has one service and one
port, and its rule that an imitated specification's own `dependency` blocks are not imitated with it.

- **An imitated specification** may have services of any platform. Each service reached over HTTP, by a
  port or a function's `url`, answers requests at an address of its own; a request is matched against the
  actions of the service it arrived at. Its other services consume.
- **Where the service under test reaches each one**: `{<dependency>.<port>}`, as now, when the
  specification has one service reached over HTTP, and `{<dependency>.<service>.<port>}` when it has
  several, as in `{core.api.public}`. `{<dependency>}` stands for the address when there is one such
  service. Whether the `dependency` block gives an address for each service with `at`, or the framework
  chooses them, as it answers every name a service looks up, is for the record that implements this.
- **Its infrastructure joins the run's**, by the names the infrastructure knows things by. Two
  declarations of one queue or bus that disagree, such as in a visibility timeout, are a mistake in the
  specifications.
- **What reaches an imitated consumer** is delivered at a step boundary, as a choice of the test case among
  everything waiting, and shrinks towards a test case without it. A report shows it as a step of its own,
  such as `legal_entity: deliver UserCreated (from sign_up#2)`.
- **A delivery line may read what it delivers**, with patterns as an effect line's, binding with `any`. A
  message goes to the action whose pattern it matches; a message that two match, or none, when it is
  delivered, is a mistake in the specifications, as a request is (ADR 0031).
- **The imitation applies** the action's rule and its `afterwards` lines, and none of its effect lines.

The syntax of a delivery line that reads its message is for the record that implements this; what it must
express is a pattern on the message's body, or on an EventBridge event's source, type and detail, with
`any`.

## Consequences

- The stand-ins go: link-service's runs imitate core-service and legal-entity-service from the
  specifications that test them, and a change to one is checked by link-service's runs, as ADR 0059 wants.
- An imitated legal-entity-service learns of the people link-service's specification signs up, from the
  same `UserCreated` events, and answers their profiles. Whether it has heard of someone yet is a choice of
  the test case, as it is in production.
- A specification whose consumers draw their messages `one of` a state its own actions fill keeps working
  when it tests its service, and cannot consume what others put when it is imitated. Its delivery lines
  are rewritten to read their messages, which also states what each consumer needs of a message.
- Two specifications imitated in one run share the infrastructure they name the same, as their services do
  in production.
- This is half of running specifications together (ADR 0059): reading a message by its contents is what a
  live consumer needs too, when the message was put by another service's specification.
