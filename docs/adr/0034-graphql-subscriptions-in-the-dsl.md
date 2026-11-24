# 0034. GraphQL subscriptions in the DSL

- **Status:** Accepted; amended by [0036](0036-check-events-after-their-action-while-later-actions-run.md), itself superseded by [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md); `close` is written `do close`, by [0039](0039-mark-an-action-s-stimulus-with-do.md); `do graphql close`, `new` for the subscription, and `for each` blocks for repeated lines, by [0040](0040-make-the-dsl-s-syntax-consistent.md)
- **Date:** 2026-10-31
- **Deciders:** project owner
- **Related:** [0006](0006-layout-of-a-reference-corpus-entry.md), [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0010](0010-package-suts-as-oci-images.md), [0021](0021-effects-in-the-dsl.md),
  [0023](0023-draw-one-of-in-the-order-values-entered-the-state.md),
  [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md),
  [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md),
  [0030](0030-resources-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [0033](0033-graphql-in-the-dsl.md), [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md),
  [open questions: protocol adapters](../open-questions.md#protocol-adapters)

## Context

ADR 0033 left subscriptions out: `request graphql` rejects a `subscription` document when the specification
is loaded. A subscription does not fit what ADR 0026 and ADR 0032 cover, which is one request and one
response:

- **It stays open across actions.** A client subscribes, and the service then sends it events until one of
  them ends the subscription.
- **Other actions cause its events.** A mutation, possibly by another viewer, sends an event to every open
  subscription it concerns. What the specification checks is that the right subscriptions get the right
  events, no others, and soon enough.
- **Its start is not acknowledged.** In the protocols GraphQL servers use, the client sends `subscribe` and
  gets nothing back until the first event. A service that registers the subscription asynchronously,
  such as through Redis, may miss a mutation that follows at once. That is correct behaviour, not a bug.
- **It travels over a transport other than one HTTP exchange.** The common ones are:
  - `graphql-transport-ws` over WebSocket, from the `graphql-ws` library, which Apollo Server documents;
  - `graphql-sse`, which uses server-sent events;
  - Apollo Router's multipart HTTP responses.

  The older `subscriptions-transport-ws` protocol is deprecated.

The open question on connections held open across actions covers the same problem for other cases: a
broker's stream of order updates, server push, and session protocols such as FIX. This record designs the
part where the framework opens the connection as a client, in terms that do not depend on GraphQL. GraphQL
subscriptions are the first protocol to use it.

## Options considered

1. **Transport.**
   - (a) **`graphql-transport-ws` over WebSocket.** It is what Apollo Server, GraphQL Yoga and Hasura
     speak, and what most clients use.
   - (b) `graphql-sse`.
   - (c) Apollo Router's multipart HTTP.
   - (d) `subscriptions-transport-ws`, which is deprecated.

   A setting can choose between them. (b) and (c) fit the same interface as (a), and can follow when a
   user needs them.
2. **How a subscription appears in a specification.**
   - (a) Subscriptions declared once, opened before every test case. Simple, but which viewer subscribes
     to what is then fixed rather than generated, and bugs in subscribing and unsubscribing go unfound.
   - (b) **An action opens one.** The action's response line binds a handle, a value the model keeps like
     an id. Other actions state the events each handle gets, and a further action closes it.
   - (c) Events are collected over the whole test case and compared with a log in the model at the end.
     This loses which action caused an event, which is what a report needs.
3. **When a subscription is in effect**, given that nothing acknowledges it.
   - (a) As soon as `subscribe` is sent. A correct service that registers asynchronously then fails.
   - (b) **After a bound the specification states, with `within` on the opening line.** The framework
     waits that long before the next action, or less if the service refuses the subscription first. It is
     a statement about the service: subscriptions take effect within this long.
   - (c) Once the VM is idle. This would be exact, but nothing detects idleness yet (ADR 0027 leaves it
     open), and it would not work with `--no-isolation`.
4. **Which action an event belongs to.**
   - (a) **The action running when it arrives, as an effect (ADR 0021).** An action lasts until its
     response is read and every effect line with a bound has been matched or its bound has passed
     (ADR 0030). An event that arrives between actions belongs to the next one.
   - (b) Events are checked against a set of pending events the model keeps, whenever they arrive. This is
     ADR 0027's machinery, which is still proposed.
5. **Stating events for every subscription that should get one.** A mutation reaches as many subscriptions
   as the test case happened to open, so the lines cannot be written out one by one.
   - (a) **`for each … where …` after an effect line.** The postfix `for each` already gives a condition or
     a value for every element of a collection. The line then stands for one line per element, filtered
     by `where`, which already adds conditions elsewhere.
   - (b) A fan-out declared on the subscription, such as "gets every message posted to its room". Short,
     but it states what the model should compute, and puts it out of sight of the action that causes the
     event.
6. **Connections.**
   - (a) **One connection for each subscription.** An event's subscription is known from its connection,
     authentication can be given per subscription, and a closed subscription's connection can stay open
     so that events sent after closing are seen.
   - (b) Several subscriptions over one connection, as browsers do. This would find bugs in how the
     service tells subscriptions on one connection apart, but it needs a rule for which subscriptions
     share a connection.
7. **The adapter interface.**
   - (a) **A session is a codec with state.** The adapter turns an opening into bytes, and turns bytes read
     into events, replies to send (such as a pong) and its next state. The framework keeps the state and
     passes it back, so the adapter still does no I/O and stays deterministic (ADR 0026).
   - (b) The adapter owns a task that reads the connection. This is ruled out by ADR 0026.
8. **Corpus entry** (ADR 0004).
   - (a) Extend `projects` with a subscription. The model is already there, but every new action makes
     the existing bugs rarer to draw, and `orphan-tasks` already needs a budget of 1,500.
   - (b) **A new entry, `rooms`**, a small chat service built for subscriptions.

## Decision

1a, 2b, 3b, 4a, 5a, 6a, 7a and 8b, if accepted.

### `rooms` in the proposed syntax

The worked example is from the proposed corpus entry: rooms owned by one viewer, where messages are posted
and edited, served by Apollo Server with `graphql-ws`.

```text
service rooms {
  …
  port api = 4000

  protocol graphql on api {
    schema = "schema.graphql"
    subscriptions = "graphql-transport-ws"
  }
}

// Each room's owner, every message's room, and the room each open subscription listens to.
state owner = empty map
state room_of = empty map
state listening = empty map

random viewers = earlier viewers or "ada" or "bob"
random room_ids = one of owner or "none"
random message_ids = one of room_of or "none"
random open_subscriptions = one of listening
random texts = text with length between 1 and 100

// A viewer may listen to their own rooms only.
action subscribe(viewer from viewers, room from room_ids) {
  request graphql """
    subscription($room: ID!) {
      messageChanged(room: $room) { id text }
    }
  """ on api with variables {"room": room}, init {"authorization": "Bearer {viewer}"}
  when room not in owner     -> expect errors [{"extensions": {"code": "NOT_FOUND"}, ...}], within 100ms
  when owner[room] != viewer -> expect errors [{"extensions": {"code": "FORBIDDEN"}, ...}], within 100ms
  otherwise                  -> {
    expect subscription any s, within 100ms
    afterwards listening[s] becomes room
  }
}

action post(viewer from viewers, room from room_ids, text from texts) {
  request graphql """
    mutation($room: ID!, $text: String!) {
      post(room: $room, text: $text) { id }
    }
  """ on api with variables {"room": room, "text": text}, headers {"Authorization": "Bearer {viewer}"}
  when room not in owner     -> expect data {"post": null}, errors [{"path": ["post"], ...}]
  when owner[room] != viewer -> expect data {"post": null}, errors [{"path": ["post"], ...}]
  otherwise                  -> {
    expect data {"post": {"id": any id}}
    // Every subscription to the room hears of the message, and no other.
    expect event on s, data {"messageChanged": {"id": id, "text": text}}, within 100ms
      for each s in listening where listening[s] = room
    afterwards room_of[id] becomes room
  }
}

action unsubscribe(s from open_subscriptions) {
  close s
  afterwards s not in listening
}

// Deleting a room ends every subscription to it.
action delete_room(viewer from viewers, room from room_ids) {
  request graphql """
    mutation($room: ID!) { deleteRoom(room: $room) }
  """ on api with variables {"room": room}, headers {"Authorization": "Bearer {viewer}"}
  when room not in owner     -> expect data {"deleteRoom": false}
  when owner[room] != viewer -> expect data {"deleteRoom": false}
  otherwise                  -> {
    expect data {"deleteRoom": true}
    expect end on s, within 100ms for each s in listening where listening[s] = room
    afterwards room not in owner
  }
}
```

`create_room` and `edit` are left out. `edit` states its event as `post` does, with the edited text.

The planted bugs, and how each is caught at the last step of its minimal case:

| Bug | Minimal case | Violation |
|---|---|---|
| `foreign-subscribe` | `bob` subscribes to `ada`'s room | `response`: expected `errors`, the subscription was accepted |
| `first-missing` | subscribe, then post | `effect`: the event line for `s` was not matched within 100 ms |
| `heard-after-close` | subscribe, unsubscribe, post | `effect`: an event on `subscription#0`, which no line accounts for |
| `double-delivery` | subscribe twice to one room, then post | `effect`: a second event on the first subscription, which no line accounts for |
| `stale-edit` | subscribe, post, edit | `effect`: the event's `text` is the text before the edit |
| `delete-keeps-open` | subscribe, delete the room | `effect`: `end on s` was not matched within 100 ms |

### New elements

These are general, and not tied to GraphQL, except where noted.

- **Opening.** A request that the protocol declares as opening a subscription opens one. For GraphQL,
  that is a document whose operation is a `subscription`. An opening has response fields of its own,
  declared by the protocol as ADR 0032 declares response fields. For GraphQL these are:
  - `subscription`, the handle, bound with `any <name>`;
  - `errors`, from a refusal, which is `[]` when left out.

  A rule states one or the other.
- **`within` on an opening** is how long the subscription may take to come into effect. The framework
  waits that long after sending it before the action ends, unless the service refuses it sooner, in which
  case the action ends then. For a protocol that declares that its openings are not acknowledged, which
  includes GraphQL's, an `expect subscription` line without `within` is an error when the specification
  is loaded. Without it, every subscription would wait the framework's 5 s.
- **Handles** are values of their own kind. They can be compared with `=` and used as keys and elements
  in the state, and reports show them as `subscription#0`, `subscription#1` and so on. The corpus' shape
  comparison treats them as references (ADR 0006). They are drawn from the state with `one of`, as any
  value is (ADR 0023).
- **Events are effects** (ADR 0021). The framework reads every open subscription for the whole test
  case. An event belongs to the action during which it arrives, or to the next action if it arrives
  between actions. Effect lines for subscriptions:

  | Line | Matches one |
  |---|---|
  | `expect event on <handle>[, <field> <pattern> …]` | event on that subscription; GraphQL's fields are `data` and `errors`, with `errors` `[]` when left out |
  | `expect end on <handle>[, errors <pattern>]` | end of that subscription by the service: GraphQL's `complete`, or `error` with its errors |

  They take `within` as ADR 0030's effect lines do. ADR 0021's closed world holds: an event or an end
  that no line accounts for is an `effect` violation, and so is a line that nothing matched.
- **`for each <name> in <collection> where <condition>`** after an effect line stands for one such line
  for each element for which the condition holds. `where` is optional. The name can be used in the line.
  The `where` after a `for each` filters, and is new for every postfix `for each`, including sums and
  lists.
- **`close <handle>`** takes the place of an action's `request` line. It ends the subscription from the
  client's side; for GraphQL, it sends `complete`. The connection is kept open until the test case ends,
  so anything the service sends on it after that is an event that no line accounts for. Closing a
  subscription that has already ended does nothing.
- **Order.** Events on one subscription are paired with lines within an action as effects are, without
  regard to order. Across actions, an event belongs to the action during which it arrived.
- **The end of a test case.** Subscriptions still open are closed, and nothing that arrives after the last
  action is checked.
- **Shrinking.** If the step that opened a subscription is deleted, its handle never enters the state.
  Later lines then do not expect its events, and an action that draws it is not chosen, as for any value
  drawn from the state.

### GraphQL

- **Settings**, in the `protocol graphql on <port>` block (ADR 0035, proposed):
  - `subscriptions`, the transport, which is `"graphql-transport-ws"` by default and the only one for now;
  - `subscription_endpoint`, the path of the WebSocket, which is `endpoint` by default.
- **Request fields** of an opening: `variables` and `headers` as for any request, the latter sent with the
  WebSocket's upgrade request. `init` is an object sent as the `connection_init` payload, which is how
  `graphql-ws` servers usually receive authentication.
- **On the wire**: an HTTP upgrade to WebSocket with the subprotocol `graphql-transport-ws`, then
  `connection_init`, then, after `connection_ack`, `subscribe` with the document and variables. Each
  `next` is an event, and `error` or `complete` is an end. A `ping` is answered with a `pong`. A
  `connection_ack` that does not come, or the service closing the WebSocket with an error code during the
  opening, is a refusal, with the code and the reason in `errors`.
- **Checking.** The schema validates the subscription document. Patterns on `data` in event lines are
  checked against its selection, as response patterns are (ADR 0033).

### The adapter interface

ADR 0032's declarations gain a session part: whether a request opens a session (decided by the adapter's
load-time `check`); the opening's response fields; the event and end fields; and whether an opening is
acknowledged. A session's codec turns the opening into bytes, and turns bytes read into events, ends,
replies to send and its next state. The framework keeps the state between reads. WebSocket framing and
the HTTP upgrade are a `websocket` adapter beneath `graphql`, layered as GraphQL is on HTTP (ADR 0026).
That layering lets a later record offer WebSocket on its own.

### Out of scope

- `graphql-sse`, multipart HTTP and `subscriptions-transport-ws`.
- Several subscriptions over one connection (option 6b).
- Connections the service opens to the framework, or pushes on, as an imitated dependency (ADR 0017,
  ADR 0031): broker streams, and session protocols such as FIX. They can build on the handles and event
  lines here, but they need a rule for which side opens the connection.
- Order of events within one action, and events the service may send at any time, with no action that
  causes them, such as a clock tick. The latter is ADR 0027's settling question.
- `@defer` and `@stream`, which also deliver a response in parts.

## Consequences

- A specification can generate who subscribes to what, and check that every event reaches exactly the
  subscriptions it should, in time. The six bugs above are of kinds that queries and mutations cannot
  show.
- The framework holds connections open across steps, and reads them between and during actions. This is
  new for the runtime, and must work through the VM's network (ADR 0010). WebSocket frames carry their
  own length, so the end of a message never depends on a close passing through.
- Each subscription costs its `within` in real time, so test cases with many subscriptions run slower.
- `within` gains a third meaning, how long an opening takes to come into effect, beside a response's and
  an effect's.
- The `websocket` adapter, and handles, events and `close`, are available to later protocols. Their open
  question narrows to connections the service opens or pushes on.
- `rooms` brings `graphql-ws` and `ws` into a corpus image.
- If accepted, ADR 0033's rejection of `subscription` documents is lifted.
