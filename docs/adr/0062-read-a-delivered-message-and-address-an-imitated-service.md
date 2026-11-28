# 0062. Read a delivered message and address an imitated service

- **Status:** Proposed
- **Date:** 2026-11-28
- **Deciders:** project owner
- **Related:** [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md),
  [0061](0061-imitate-a-service-from-its-real-specification.md)

## Context

ADR 0061 decides that an imitated specification's services reached over HTTP each answer at an address of
their own, and that a delivery line may read what it delivers with patterns, binding with `any`. It leaves
two pieces of syntax to the record that implements it:

1. **How a delivery line reads its message.** Today a delivery action names the thing it delivers as its
   one argument, drawn `one of` a state: `action create_person(e from one of signups)` with
   `do sqs deliver e from sqs.legal_entity_events`, and reads what it needs from the state
   (`signups[e]`). A message another specification put is in none of its states.
2. **Where each imitated service is.** Today `imitate "<file>" at "<host>:<port>"` places the one port.
   With several services, or several ports, each needs an address, and ADR 0061 left open whether the
   specification names them or the framework chooses them.

What exists to build on: an effect line's fields are patterns, with `any` and `...`
(`expect eventbridge put to eventbridge.shared with source …, detail {"userId": any p, ...}`); a handle keeps
its identity when it is routed, so an EventBridge event delivered from a queue is still that event
(ADR 0047); and `imitate sqs at "sqs.test:80"` places an imitation of infrastructure.

## Options considered

1. **How a delivery line reads its message.**
   - (a) **`with` fields on the delivery line, those of the line that put the thing**: an EventBridge
     event's `source`, `detail_type` and `detail`, a message's `body`, `group` and `attributes`. The
     handle's slot is `any <name>` when the action needs the handle, or is left out, as an effect line's
     `new` slot may be. What the line binds, the rest of the action reads, as it reads arguments: the line
     is the action's stimulus.
   - (b) `with body …`, matching the body the queue holds: what the service reads, an EventBridge event's
     envelope included. One set of fields for everything a queue delivers, but a pattern on an event spells
     out the envelope (`"detail-type"`, `...` for the fields nobody checks), and a target that is a function
     has no body.
   - (c) A pattern in the argument, such as `e from sqs.legal_entity_events where …`. A second meaning for
     an argument, and the conditions it needs (a field of the detail) are not expressions today.
2. **Where each imitated service is.**
   - (a) An `at` line for each port, in the dependency block: `at <service>.<port> "<host>:<port>"`, and
     `imitate "<file>"` loses its own `at`. One form, but the lines grow with the dependency's services, not
     with what the caller uses, and the host they add is read by nothing: the service under test reaches
     each port through `{…}` in its `env`.
   - (b) `imitate "<file>" at …` stays for a specification with one port, and several ports need `at` lines.
     Nothing changes for today's specifications, and there are two forms.
   - (c) **The framework chooses every address**, and `imitate "<file>"` has no `at`. Nothing grows with the
     dependency, and the address does not depend on how the dependency is played, so a run that plays it
     live (ADR 0059) reaches it at the same `{…}`. An imitation of infrastructure still has an `at`, and a
     service that does not take a dependency's address from its configuration cannot be given one.

## Decision

1a and 2c.

- **A delivery line that reads its message** has `with` fields, those of the operation that put the thing:
  `source`, `detail_type` and `detail` for an EventBridge event, `body`, `group` and `attributes` for a
  message sent to a queue. They are patterns, as an effect line's are. A field left out is not checked.
- **Its slot** is the name of an argument drawn `one of` a state, as today; or `any <name>`, which binds the
  handle; or left out. What the line binds with `any` is read in the rest of the action, rules included.
- **A message goes to the action whose line matches it**: the action whose argument can draw it, or whose
  `with` fields it meets. A message two actions take is a mistake in the specification.
- **A message no action takes** breaks what its consumer relies on: the consumer's delivery lines state
  what it needs of a message, as ADR 0059 has each consumer do. When a live service put it, that is an
  `effect` violation naming the step that put it and the consumer. When a specification put it, from a `do`
  line or as an imitation, it is a mistake in the specifications, naming the line that put it and the
  consumer's specification.
- **The framework places an imitated specification's ports**, each at a host of its own, and
  `imitate "<file>"` has no `at`. The service under test reaches them only through `{<dependency>}`,
  `{<dependency>.<port>}` and `{<dependency>.<service>.<port>}` (ADR 0061). Which host a port gets is the
  framework's, and not part of the language. An `at` for a service that cannot be configured waits for one
  that needs it.

### In the proposed syntax

legal-entity-service's consumer, taking any `UserCreated`, whoever put it:

```text
action create_person() {
  do sqs deliver from sqs.legal_entity_events with
    source "pluto.auth@UserCreated",
    detail {"userId": any person, ...}
  expect http POST "/createOrUpdateLegalEntityPermissions" to authorization.api with
    body {"personId": person, "legalEntityId": person}
  when person in persons -> expect response with deleted true
  otherwise              -> { … }
}
```

link-service imitating the other two from the specifications that test them, and reaching them as it
does today:

```text
dependency core {
  imitate "../../core-service/spec/core.pbt"
}

dependency legal_entity {
  imitate "../../legal-entity-service/spec/legal-entity.pbt"
}

service link {
  …
  env CORE_SERVICE_API_URL = "http://{core}"
  env LEGAL_ENTITY_SERVICE_API_URL = "http://{legal_entity}"
}
```

## Consequences

- legal-entity-service's specification drops `signups`, which only carried who an event was about, and
  states what its consumer needs of a `UserCreated` in the line that takes it.
- A producer that drops a field a consumer reads, such as a `UserCreated` without its `userId`, is found
  when the two run together, at the step that put the message, not later as a consumer that fails.
- A consumer's specification no longer has to put the messages it consumes. Whether it still plays their
  producer, as legal-entity-service's plays the MitID webhook, is its author's choice, and decides whether
  it can test its service alone.
- The corpus's three imitations, in `checkout` and `deposits`, lose their `at`, and `language.md`
  describes delivery lines that read their message and where imitated ports are once this is implemented.
- Whether a `dependency` block should say `imitate` at all, once a run chooses how each dependency is
  played, is left to the open question "How a dependency is played, if the run chooses".
