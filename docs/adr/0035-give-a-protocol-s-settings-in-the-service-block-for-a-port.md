# 0035. Give a protocol's settings in the service block, for a port

- **Status:** Proposed
- **Date:** 2026-10-31
- **Deciders:** project owner
- **Related:** [0013](0013-run-configuration.md), [0021](0021-effects-in-the-dsl.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [0033](0033-graphql-in-the-dsl.md), [0034](0034-graphql-subscriptions-in-the-dsl.md),
  [0039](0039-mark-an-action-s-stimulus-with-do.md), [0040](0040-make-the-dsl-s-syntax-consistent.md)

## Context

ADR 0032 (option 3c) gives a protocol's settings in a top-level `protocol <name> { … }` block, one for each
protocol in the specification. It kept them out of the `service` block for two reasons:

- the `service` block says how the service is run (ADR 0013), not how it is spoken to;
- the `service` block's entries are the framework's, and settings from every protocol would share their
  names with the framework's and with each other's.

The settings that exist are GraphQL's (ADR 0033 and ADR 0034):

- `endpoint`, the path of the endpoint;
- `schema`, the SDL file;
- `subscriptions`, the transport for subscriptions;
- `subscription_endpoint`, the path for subscriptions.

Each of these describes one endpoint on one port, not the protocol everywhere. One block for the whole
file is enough only while a specification speaks GraphQL to one place. That stops being the case when:

- **the service has several ports.** ADR 0013 allows a port name for each port the actions use; the
  implementation has one for now. A public API and an admin API are often separate GraphQL endpoints with
  separate schemas.
- **a dependency speaks GraphQL** (ADR 0031, proposed). The dependency's settings describe its ports, not
  the service's.
- **the service calls a GraphQL API.** ADR 0033 leaves `expect graphql …` as an effect line for later. It
  would be checked against that API's schema, not the service's.

A port's number and the schema it serves are facts about the same thing. Settings belong with the port,
in the block that declares it.

The `service` block's syntax has two shapes for entries that the language already uses:

- named, repeatable entries, `<keyword> <name> = <value>`, which are `port api = 4000` and
  `env NAME = "…"`;
- blocks, `<keyword> <name> { … }`, as `service`, `action` and ADR 0031's `dependency` are.

A block never follows `=`. Blocks otherwise open only after `->`, in a rule.

[ADR 0040](0040-make-the-dsl-s-syntax-consistent.md), proposed, gives each preposition one meaning: `to` a
destination, `from` a source, `on` a channel, `at` an address something listens at. A request line names
its port as `to <service>.<port>`.

## Options considered

1. **Where settings are given.**
   - (a) A top-level block for the whole specification, as ADR 0032 decides.
   - (b) A top-level block for each port, `protocol graphql for admin { … }`. The scope is right, but a
     port's settings sit away from the port, outside the block that declares it.
   - (c) Entries directly in the `service` block. They would share names with the framework's entries and
     with each other's, and say nothing of which port they are for.
   - (d) A block after the port's number, `port admin = 4001 { protocol graphql { … } }`. This puts a block
     after `=`, which nothing else in the language does.
   - (e) A port as a block of its own, `port admin 4001 { … }`. Everything about a port is in one place,
     but every port line changes, including ADR 0013's form. `port` would also stop having the same shape
     as `env`, the other named entry.
   - (f) **A `protocol <name> for <port> { … }` block inside the `service` block.** It has the shape of a
     block, and names the port as the `service` block does, by its name alone. `port <name> = <number>`
     stays as it is. The protocol's name keeps its settings apart from the framework's entries and from other
     protocols' settings, which meets ADR 0032's second reason. Its first reason is set aside: how a port
     is spoken to is part of what the port is.
   - (g) Named endpoints. A declaration binds a name to a protocol, a port and settings, and request lines
     name the endpoint. This would also cover two endpoints on one port, but it changes what every request
     line names.
2. **Naming the port.**
   - (a) Optional, with a block without it applying to every port. With one port this is shorter, but it
     needs rules for when a block with a port and a block without one could both apply.
   - (b) **Required.** Each block applies to one port, and one block for each protocol and port applies.
3. **The word before the port.**
   - (a) `on`, as a protocol is served on a port. ADR 0040 keeps `on` for a channel, such as a
     subscription an event arrives on, which a port is only loosely.
   - (b) **`for`**: the block is the protocol's settings for that port. It reads as configuration, which
     the block is, rather than as a place a line acts on, and no other line uses `for` before a place.
4. **Settings for a destination**: a place the service connects to, named `"<host>:<port>"` in effect lines
   (ADR 0021), which no `service` block declares.
   - (a) A top-level `protocol` block kept for destinations alone. Settings would then live in two places.
   - (b) **In whichever block declares the destination**, in the same form. Today no block declares one.
     If ADR 0031 is accepted, a dependency's specification gives them in its own `service` block. A
     destination that is neither the service nor a dependency gets a place for settings when a protocol
     needs settings there, which is first when GraphQL effect lines are designed.

## Decision

1f, 2b, 3b and 4b, if accepted. This supersedes ADR 0032's option 3c: the top-level `protocol` block is
removed.

### In the proposed syntax

```text
service shop {
  image = "node:22-alpine@sha256:…"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}", "--admin-port", "{admin}"]
  port api = 4000
  port admin = 4001
  ready_timeout = 20s

  protocol graphql for api {
    schema = "schema.graphql"
  }

  // The admin API has its own schema, at its own path.
  protocol graphql for admin {
    schema = "admin.graphql"
    endpoint = "/admin"
  }
}
```

### Rules

- **`protocol <name> for <port> { <setting> = <value> … }`** is an entry of the `service` block. The
  settings, their types, their defaults, and file settings read relative to the specification are as
  ADR 0032 decides.
- **Which settings a request uses.** A request line `do <protocol> … to <service>.<port>` (ADRs 0039 and
  0040) uses that service's block for that protocol and port. If there is none, it uses the protocol's
  defaults.
- **Errors, reported when the specification is loaded:**
  - a protocol the framework does not know;
  - a port the `service` block does not have;
  - two blocks for the same protocol on the same port;
  - a setting that the protocol does not have, as before.
- **Dependencies.** A dependency's specification gives the settings for its own ports in its own `service`
  block. Requests the user's service sends it are read with those settings. This applies if ADR 0031 is
  accepted.

### Out of scope

- Two endpoints of one protocol on one port, such as two GraphQL schemas at two paths (option 1g). This
  can be added later by naming endpoints.
- Settings for a destination that no block declares (option 4b). They wait for the first protocol that
  needs them there.
- Settings that apply to a protocol everywhere, rather than to a port. None exist yet.

## Consequences

- A port's settings are in the block that declares the port, and a reader finds them by the port's name,
  which request lines name after the service's.
- Several ports and GraphQL dependencies each get their own settings without another change to the
  language.
- Port lines, `env` lines and the rest of ADR 0013's `service` block are unchanged.
- Every specification that has a top-level `protocol` block moves it into the `service` block and adds
  `for <port>`: in the corpus, `projects` and `rooms`. `docs/language.md`, the parser, the checker and the
  formatter change with it.
- The checker and the interpreter look settings up by protocol and port. The adapter is unchanged: it
  still receives one set of settings for each request it checks or encodes.
- If accepted, ADR 0032's status line notes that its option 3c is superseded by this record.
