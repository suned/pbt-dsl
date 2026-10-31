# 0026. Write protocol adapters in Rust as two-way codecs

- **Status:** Accepted
- **Date:** 2026-10-30
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md),
  [0011](0011-form-of-the-dsl-and-its-model-language.md), [0012](0012-syntax-of-the-dsl-version-1.md),
  [0017](0017-test-services-that-depend-on-other-services.md), [0021](0021-effects-in-the-dsl.md),
  [open questions: protocol adapters](../open-questions.md#protocol-adapters)

## Context

HTTP is the only protocol, and it is wired into three places by name: the parser dispatches `request http`
to HTTP's own grammar, the checker looks up HTTP's response fields, and the interpreter calls the HTTP
client. A second HTTP implementation, in `pbt-net`, reads the requests a service sends (ADR 0021) and
answers them. GraphQL is next (ADR 0011), and users will want protocols the framework does not ship.

There are two ways to let protocols be added without changing the core:

- describe protocols in the DSL, and write HTTP, GraphQL and users' protocols that way; or
- give adapters a native interface, and build HTTP and GraphQL on it like any other adapter.

Whichever is chosen, an adapter is used in both directions. The framework sends requests to the service
and reads its responses. Since ADR 0021 it also reads the requests the service sends and answers them, and
ADR 0017's imitation needs real answers rather than a fixed one.

## Options considered

1. **A protocol-description language inside the DSL.** One mechanism for built-in and user protocols, and
   no native code. But real protocols need byte framing, chunked encoding, TLS, compression, HTTP/2 and
   protobuf, so the DSL would grow loops, byte buffers and parser state: a general-purpose language, which
   ADR 0011 rejects. Protocol code would sit in the files the reviewer reads to learn what the service does.
   And TLS or HTTP/2 would still need native code, so the project would build both mechanisms.
2. **Adapters in Rust, each owning its I/O.** An adapter gets a stream and does what it likes. Simple to
   write, but adapters then decide timeouts, retries and when a message ends, which replay and shrinking
   depend on (ADR 0008), and the framework cannot observe or fake their traffic uniformly.
3. **Adapters in Rust as codecs; the framework owns the I/O.** An adapter turns values into bytes and bytes
   into values, and says when a message is complete. The framework keeps the connections, the timeouts and
   the observation.

Under option 3, how a request is written for a protocol has choices of its own:

- (a) **No syntax of the adapter's own.** Every protocol uses one protocol-neutral request form over its
  declared fields. Uniform, but HTTP's `GET "/path"` would read worse, and so would other protocols' own
  conventions.
- (b) **The adapter declares a template that the framework parses.** Each protocol reads in its own
  terms, while parsing, formatting, error messages and recovery stay in the framework and work the same
  for every protocol. A template is data, so it crosses a process or WebAssembly boundary as easily as the
  field declarations.
- (c) **The adapter gets the parser**, as HTTP's parse function does today. Anything can be expressed, but
  the parser's internals become an interface that cannot change freely, each adapter must also format
  and recover from errors, adapters can clash with core keywords and with each other, and across a process
  boundary parsing would need a call per token.

## Decision

We will write protocol adapters in Rust as **two-way codecs** (option 3), behind one interface inside the
framework, with request syntax declared as a template the framework parses (b). HTTP moves onto it, and
GraphQL is built on it. Protocols are not described in the DSL.

An adapter:

- **declares its request fields and its response fields, with their types.** The checker validates
  requests and `expect` against them when the specification is loaded, as it already does for `expect`
  (ADR 0012). Fields can draw their valid values from a schema the adapter reads, such as a GraphQL
  schema's fields or a gRPC service's methods, so an unknown operation is rejected at load time too.
- **may declare a request template, which the framework parses.** A template is a sequence of fixed
  words, expression slots, choices from a fixed set and optional clauses, each mapped to a declared field.
  HTTP's request line is HTTP's template: a method from a fixed set, a path, `on` and a port, and an
  optional `with body` clause. A template uses the framework's tokens and expressions, adds none of its
  own, and ends at a point the parser can recover from. The same template is used after `request` and
  after `expect` (ADR 0021). The template only maps words to fields; what a missing optional clause means
  (send none, or do not check) is the framework's, by position. An adapter never gets the parser.
- **works in both directions.** As a client, it encodes a request and decodes the response. As a server,
  it decodes a request the service sent and encodes an answer. Both are needed: the first for actions, the
  second for effects (ADR 0021) and imitated dependencies (ADR 0017).
- **finds the end of a message** in the bytes read so far. The framework reads until the adapter says a
  message is complete, so that, for example, an HTTP response with a `Content-Length` is complete without
  waiting for the connection to close.
- **is deterministic and does no I/O of its own.** It does not open connections, read the clock or draw
  random values. The framework provides the bytes and anything else it needs.
- **may be layered on another adapter.** GraphQL is carried by HTTP, and gRPC by HTTP/2; an adapter can
  build on the one beneath it rather than re-implement it.

How adapters the framework does not ship are loaded (a crate built into a custom `pbt`, a separate process
speaking a message protocol, a WebAssembly component) is not decided here. A codec that does no I/O can be
wrapped by any of them. Dynamic libraries are ruled out, because Rust has no stable ABI.

A simple text protocol, one request and one reply per line as in Redis or memcached, may later be a
built-in adapter that a specification configures. That is a configured adapter, not a protocol language.

## Consequences

- Adding a protocol does not change the parser, the checker or the interpreter. The parser loses its
  HTTP-specific code; HTTP's request line, and ADR 0021's `expect http …`, are read from HTTP's template.
- `pbt-http` and the HTTP handling in `pbt-net` become one adapter, used from both sides.
- Timeouts, connection handling and the vsock workaround (ADR 0010) live in one place, not in each adapter.
- Protocols in which the service speaks first, or that keep a connection open across actions (WebSocket,
  server push), need more of the interface than one request and one response. They are not designed here.
- Open: the exact form of a template (which parts it may have, and how a reader learns a protocol's
  form), and how external adapters are loaded ([open questions](../open-questions.md#protocol-adapters)).
