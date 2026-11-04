# 0032. Declare a protocol's request form, fields and settings as data

- **Status:** Accepted; the request line starts with `do` instead of `request`, by [0039](0039-mark-an-action-s-stimulus-with-do.md); the request line names `to <service>.<port>`, and every `expect` line has a head, by [0040](0040-make-the-dsl-s-syntax-consistent.md)
- **Date:** 2026-10-31
- **Deciders:** project owner
- **Related:** [0012](0012-syntax-of-the-dsl-version-1.md), [0013](0013-run-configuration.md),
  [0021](0021-effects-in-the-dsl.md), [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md), [0033](0033-graphql-in-the-dsl.md),
  [open questions: protocol adapters](../open-questions.md#protocol-adapters)

## Context

[ADR 0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md) (proposed) makes protocol adapters
two-way codecs behind one interface, with request syntax declared as a template the framework parses. It
leaves open what a template may contain, and how a reader of a specification learns a protocol's form.
GraphQL ([ADR 0033](0033-graphql-in-the-dsl.md)) is the second protocol, and the first that needs more
than HTTP has today:

- a part of the request that is fixed when the specification is written and that the adapter should check
  then: a GraphQL document, against a schema;
- configuration that belongs to the protocol rather than to one request: the endpoint path, the schema;
- response fields that are the fields of the protocol beneath it: GraphQL's `status`, from HTTP;
- a response field whose shape depends on the request: GraphQL's `data` has the shape of the document's
  selection.

Protocols the framework does not ship are expected too, written by users. Whatever an adapter declares
must therefore be data that can cross a process or WebAssembly boundary (ADR 0026), and must not need
the parser.

Two existing lines already fix much of the shape. The request line is
`request http <METHOD> "<path>" on <port> with body <value>` (ADR 0012), and ADR 0021's effect line repeats
it after `expect`. ADR 0031 (proposed) adds a field to it: `with headers {…}, body {…}`. An `expect` line
is a list of named fields, `expect status 200, body {…}` (ADR 0012).

## Options considered

1. **What a template may contain.**
   - (a) A general grammar of fixed words, slots, choices and optional clauses in any order (ADR 0026's
     sketch). Each protocol could read in its own way, but every protocol would have its own clauses, and
     a reader would learn a new grammar per protocol.
   - (b) **A head, then the framework's own parts.** A request line is always
     `request <protocol> <head> on <destination> [with <field> <value>, …]`. Only the head is the
     protocol's: a short sequence of fixed words, choices from a fixed set, and slots. What follows `with`
     is a list of named request fields, written as an `expect` line's fields are, so a request's fields and
     a response's fields read the same way. HTTP's head is `<METHOD> <path>`, and `with headers {…},
     body {…}` is already this shape.
   - (c) No head: every protocol is `request <protocol> on <port> with <field> <value>, …`. Uniform, but
     `request http with method "GET", path "/a"` reads worse than HTTP's own form, and a GraphQL document
     would be one field among the others rather than what the request is.
2. **Slots.**
   - (a) Every slot is an expression.
   - (b) **A slot is an expression or a constant.** A constant is a literal, known when the specification
     is loaded, which the adapter may check then: a GraphQL document against its schema, a gRPC method
     against a service definition. An expression is checked by the framework for its type, as today.
3. **Configuration that belongs to the protocol.**
   - (a) A clause in every request line. Repeated in every action.
   - (b) Entries in the `service` block. The block describes how the service is run (ADR 0013), not how it
     is spoken to, and its entries are the framework's, not each protocol's.
   - (c) **A `protocol <name> { <setting> = <value> … }` block**, shaped like the `service` block and
     ADR 0031's `dependency` block: a name, then entries. The adapter declares its settings, with a type
     and a default, and the checker reports an unknown setting or a required one without a value. A
     setting's value is a constant. A setting that names a file is read by the framework, relative to the
     specification, and passed to the adapter, which does no I/O of its own (ADR 0026).
4. **A response field's value when an `expect` line leaves it out.**
   - (a) Not checked, for every field of every protocol, as today.
   - (b) **Not checked, unless the adapter declares a value for the field when it is left out.** The
     declaration is data, shown wherever the protocol's fields are listed. It is for a field whose absence
     from a line a reader would take as a statement, such as GraphQL's `errors`: a line that states only
     the data of a response is read as "this data, and no errors".
5. **Fields that depend on the request.** The type of GraphQL's `data` is the shape of the document's
   selection. Without that, the checker cannot see a misspelt field in an `expect` line's pattern.
   - (a) **The adapter's load-time check may return a shape for a response field**, for that request: the
     fields of an object, and whether each may be `null`. The checker matches the `expect` lines of the
     action against it, as it checks types today.
6. **Layering** (ADR 0026: GraphQL is carried by HTTP).
   - (a) **A layered adapter never sees bytes.** It turns its request fields into the request fields of the
     adapter beneath it, and that adapter's response fields into its own. Its response fields may include
     the lower adapter's, by name and type, such as HTTP's `status`.

## Decision

1b, 2b, 3c, 4b, 5a and 6a, if accepted, with ADR 0026.

### The interface

An adapter is described to the framework, and called by it, only through these, all data:

- **A declaration**: its name; its head, as a sequence of fixed words, choices (a name and its fixed set
  of words) and slots (a name, a type, and whether it must be a constant); its request fields with their
  types; its response fields with their types and, for some, the value when left out; its settings, with
  a type, a default, and whether they name a file; and the adapter beneath it, if any.
- **A check**, at load time: given a request's constants and the settings' values (with the contents of
  files), the diagnostics, each placed in a constant by offset, and any shapes of response fields.
- **Encode and decode**, as ADR 0026 describes: given the request's values, the bytes to send, or the
  lower adapter's request fields; given bytes read, whether a message is complete and how long it is; given
  a complete message, the response's fields. And in the other direction for a request the service sends.

The types are the framework's: integer, text, a body (text or a JSON value), a JSON value, and headers
(names to text). Constants are text or integers.

How a crate, a process or a WebAssembly component provides this interface stays open, as ADR 0026 leaves it.
The interface has nothing that only a Rust crate could provide, so each of them can.

### What a reader sees

- `pbt check` names a protocol's form in its messages, from the declaration: for example, that HTTP's
  request is `request http <METHOD> <path> on <port> [with headers …, body …]` and what its response
  fields are.
- Each built-in protocol has a section in [`docs/language.md`](../language.md) listing its head, its
  request and response fields, the values of fields left out, and its settings.

## Consequences

- The parser gains one generic rule for a request line and one for a `protocol` block, and loses HTTP's
  own. A protocol cannot add keywords, and cannot change what follows its head.
- HTTP fits unchanged: its head is `<METHOD> <path>`, its request fields `body` (and `headers`, with
  ADR 0031), its response fields `status` and `body`. ADR 0021's `expect http …` reads from the same
  declaration.
- A user's adapter needs no change to the framework's syntax, and its documentation can be generated from
  its declaration.
- A protocol whose request is not one head and a list of fields, such as a sequence of messages on one
  connection, is not covered, as ADR 0026 already says of such protocols.
- An adapter's check runs at load time, before anything runs, so mistakes in constants, such as a GraphQL
  document that does not match the schema, are reported with their place in the file, as other mistakes
  are.
- Open: how external adapters are loaded, and whether `pbt` gains a command that lists a protocol's
  declaration (ADR 0014).
