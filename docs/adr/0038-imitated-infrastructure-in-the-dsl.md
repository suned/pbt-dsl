# 0038. Imitated infrastructure in the DSL

- **Status:** Accepted; `new` for a sent message, `to`/`from <dependency>.<queue>`, the imitation at the head, and one effect for each line, by [0040](0040-make-the-dsl-s-syntax-consistent.md); `new` in an effect line, by [0047](0047-imitate-eventbridge-and-route-between-imitations.md); SQS message attributes, by [0055](0055-imitate-sqs-message-attributes.md)
- **Date:** 2026-11-02
- **Deciders:** project owner
- **Related:** [0013](0013-run-configuration.md), [0017](0017-test-services-that-depend-on-other-services.md),
  [0021](0021-effects-in-the-dsl.md), [0028](0028-generate-structured-and-invalid-input.md),
  [0030](0030-resources-in-the-dsl.md), [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [0034](0034-graphql-subscriptions-in-the-dsl.md), [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0039](0039-mark-an-action-s-stimulus-with-do.md), [open questions: DSL](../open-questions.md#dsl)

## Context

[ADR 0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md) decides what an
imitation of infrastructure is: a component the framework drives, which declares its resources,
operations, observations, readable state and choice points as data, and which users can write for
infrastructure the framework does not ship. This record is the syntax for using one in a specification,
with [`corpus/fulfilment`](../../corpus/fulfilment/SPEC.md) as the worked example. It is deliberately
narrow: the first slice, not everything ADR 0037 says a specification must eventually express. But it must
not make the next slice, faults, hard.

The syntax must not be SQS's. Whatever a specification writes for SQS, it must write in the same shape for
an imitation a user writes for Kafka, EventBridge or a broker of their own, with words that imitation
declares. The language may have no keyword that only one imitation needs.

The syntax should also follow the user's model of a test, not the framework's division of work. The user's
model is that pbt decides when a message is sent and when it is delivered. That a send is the test's and a
delivery happens within the imitation's contract is the framework's concern.

`fulfilment` consumes orders from a standard SQS queue and sends shipment requests to a FIFO queue. Five
of its eight bugs need only what the contract allows when every call succeeds: a message delivered
again, messages out of order, several in one receive, a FIFO queue dropping a duplicate, and a body that
is not JSON. The other three, `delete-before-send`, `failed-entries-ignored` and `skip-seen-messages`, need
calls and batch entries that fail, and are left to the record on faults. For the five, a specification must
be able to say:

1. **what infrastructure there is**: SQS, imitated, with two queues, one of them FIFO;
2. **where the service finds it**, in a VM and without isolation;
3. **what other services put on it**: orders, sent as another producer would, with bodies drawn as any
   value is, including invalid ones and text that is not JSON;
4. **what the service does with each message delivered**, whenever it is delivered: how the model changes,
   what it sends, and whether it deletes the message;
5. **what the infrastructure holds** once the service is done: whether each shipment got into the queue.

## Options considered

1. **Declaring the infrastructure.**
   - (a) A block of its own, `infrastructure sqs { … }`: a second kind of block for something the service
     depends on.
   - (b) **ADR 0031's `dependency` block**, with `imitate <name>` in place of `imitate "<file>"`: a bare
     name is an imitation (ADR 0037), a quoted file is a specification (ADR 0031). Resources are blocks
     inside it, `<kind> <name> { <setting> = <value> … }`, shaped like ADR 0035's
     `protocol <name> on <port> { … }`. The kinds and their settings are the imitation's.
2. **Where the service finds it.** A service finds infrastructure by addresses in its environment.
   - (a) Written out: `"http://sqs.test"`. Works in a VM, where the framework answers every name
     (ADR 0021), but not without isolation, where the imitation listens on a host port.
   - (b) **`{<dependency>}` in `command` and `env`**, standing for the address the service reaches the
     imitation at, `<host>:<port>`, as `{api}` stands for a port's number (ADR 0013).
3. **How pbt's operations on the infrastructure are written**: sending a message to a queue, and
   delivering one to the service.
   - (a) Lines of the language's own per operation (`send … to orders`, `deliver m`, as `close s` is a
     line of its own in ADR 0034). Every other imitation would need words added to the language.
   - (b) A handler for deliveries, a second kind of declaration beside `action`. ADR 0031 rejected the
     same for webhooks.
   - (c) The request line: `request sqs send on orders …`. General, but `request` then no longer means
     something sent to the service: a send goes to the queue, and on the wire the service is the one that
     asks SQS for messages.
   - (d) The same shape headed by a keyword of its own, `perform sqs send on orders …`, or one keyword
     for sends and another, such as `whenever`, for deliveries, to mark that a delivery happens only when
     the contract allows. The second draws a line the user does not think in terms of.
   - (e) No keyword: the line starts with the dependency's name, `sqs send any m on orders …`. A line
     that starts with a name is unambiguous, since every other line of an action starts with a keyword,
     but the line that does something no longer stands out from the rules and expectations around it.
   - (f) **`do`, the keyword [ADR 0039](0039-mark-an-action-s-stimulus-with-do.md) proposes for every
     action's stimulus**: `do sqs send any m on orders with body …` and `do sqs deliver m on orders`, as a
     request is `do http GET …`. The head (`send`, `deliver`) and the fields after `with` are the
     imitation's, declared as a protocol declares its own (ADR 0032), so a Kafka imitation declares its
     own, such as a record polled from a partition, in the same shape.
4. **Binding what an operation returns**, such as the message a send creates.
   - (a) In an `expect` line, `expect message any m`, as `expect subscription any s` binds a
     subscription (ADR 0034). But a send to the imitation cannot fail, so the line binds and checks
     nothing.
   - (b) A slot in the head that introduces a new name, `do sqs send m on orders`. A second way of binding a
     name beside `any`, and a reader cannot tell from the line whether `m` is new.
   - (c) `… as m`. `as` already converts times and durations.
   - (d) **`any <name>` in a slot of the head**: `do sqs send any m on orders`. `any <name>` is how the
     language binds a value that pbt does not choose, in a response's patterns, an effect's path and
     ADR 0031's `afterwards` lines; the message is the imitation's. Every name is then bound in one of three
     ways: an argument (`x from …`), which pbt draws; `any x`, which something else picks; and
     `for each x in …`.
5. **Operations inside other actions.** An action could hold a send, a delivery and a request together.
   Rejected: what pbt can vary is what happens between steps, and every bug in the slice needs something
   between a send and its delivery, or between two deliveries. A bundle fixes the order, and becomes an
   example-based test. The service also handles a message against the state at its delivery, not at its
   send, so the delivery's change to the model belongs at its own point in the sequence. Rules, effects,
   bounds, shrinking and reports all rely on one stimulus per action.
6. **What the service sends to the infrastructure.**
   - (a) An effect line that matches a message the queue accepted. Under faults, whether a message is
     accepted is the imitation's choice, so such a line could no longer be required, and every line would
     need a condition.
   - (b) **An effect line that matches the service's calls**, `expect sqs send on shipments with body …`,
     the operation's line without `do`, as ADR 0039 writes every effect line.
     It matches every call the service made that it describes, whatever the infrastructure did with it, as
     ADR 0031's line for a call to a dependency matches every call with matching arguments. The service
     must try; what got in is the infrastructure's state (7).
7. **What the infrastructure holds.**
   - (a) **`<dependency>.<resource>`** reads the imitation's state of a resource, as ADR 0031's
     `provider.<state>` reads a dependency's. In an action, it is read as it is once the step has ended,
     as ADR 0031 reads a dependency's state once its response has arrived: what the infrastructure did
     during the step is an input to what the service must do.
8. **Whether the service deleted the message.**
   - (a) An effect line for the call that deletes it. It would need a rule for "deleted" and one for
     "kept", and nothing chooses between them: whether a send got in is not known before the step.
   - (b) **A result field of the operation, declared by the imitation**, written in an `expect` line as a
     response's fields are: for `deliver`, `deleted`, whether the service deleted the message before it
     was done with the step. Its expected value is a condition, and may read the infrastructure (7):
     deleted exactly when the order's shipments are all in the shipments queue. Another imitation declares
     the result fields of its own operations, such as an offset committed.

## Decision

1b, 2b, 3f, 4d, 6b, 7a and 8b, if accepted with ADR 0039, and not 5. This amends ADR 0037's declaration in
two ways:

- an imitation declares which of its operations deliver something to the service, such as SQS's
  `deliver`, and their result fields;
- a slot of an operation's head may bind a value the imitation picks, written `any <name>`, besides the
  value and constant slots of ADR 0032.

### `fulfilment` in the proposed syntax

```text
// A warehouse that reserves stock for orders it receives from an SQS queue, and asks for each reserved line
// to be shipped on a FIFO queue (SPEC.md).
service fulfilment {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}"]
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  env ORDERS_QUEUE_URL = "http://{sqs}/000000000000/orders"
  env SHIPMENTS_QUEUE_URL = "http://{sqs}/000000000000/shipments.fifo"
  port api = 8080
  ready_timeout = 20s
}

// SQS, imitated by the framework: whatever its contract allows is a choice.
dependency sqs {
  imitate sqs on "sqs.test:80"

  queue orders {
    visibility_timeout = 30s
  }

  queue shipments {
    name = "shipments.fifo"
    fifo = true
  }
}

// The quantity available of each SKU, and every order the service has a record of. The messages other
// services sent to the orders queue: the order, lines and shipments of each placement, the order of each
// cancellation, and every message that is neither.
state stock = empty map
state orders = empty map
state placed_order = empty map
state placed_lines = empty map
state placed_shipments = empty map
state cancelled_order = empty map
state invalid = empty set

random skus = earlier skus or text matching /[A-Za-z0-9_-]{1,32}/
random order_ids = earlier order_ids or text matching /[A-Za-z0-9_-]{1,64}/
random quantities = integer between 0 and 1000000
random placed = {
  "type": "placed",
  "order": order_ids,
  "lines": list of {"sku": skus, "quantity": integer between 1 and 1000} unique by "sku"
    with length between 1 and 10,
}
random cancelled = {"type": "cancelled", "order": order_ids}
// Never a message: a message is a JSON object.
random not_json = text matching /[a-z ]{1,32}/

// No request makes the service fail.
expect status any code where code < 500

action set_stock(sku from skus, quantity from quantities or invalid quantities) {
  do http PUT "/stock/{sku}" on api with body {"quantity": quantity}
  when quantity not in quantities -> expect status 400, body {"error": "invalid_quantity"}
  otherwise                       -> {
    expect status 200, body {"sku": sku, "available": quantity}
    afterwards stock[sku] becomes quantity
  }
}

action get_stock(sku from skus) {
  do http GET "/stock/{sku}" on api
  when sku in stock -> expect status 200, body {"sku": sku, "available": stock[sku]}
  otherwise         -> expect status 200, body {"sku": sku, "available": 0}
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" on api
  when id in orders -> expect status 200, body {"id": id, "status": orders[id]["status"]}
  otherwise         -> expect status 404, body {"error": "not_found"}
}

// Other services send orders to the orders queue.
action place(placement from placed) {
  do sqs send any m on orders with body placement
  afterwards placed_order[m] becomes placement["order"]
  afterwards placed_lines[m] becomes placement["lines"]
  // The shipment the service must send for each line, if it reserves the order.
  afterwards placed_shipments[m] becomes [
    {"order": placement["order"], "sku": l["sku"], "quantity": l["quantity"]}
      for each l in placement["lines"]
  ]
}

action cancel(cancellation from cancelled) {
  do sqs send any m on orders with body cancellation
  afterwards cancelled_order[m] becomes cancellation["order"]
}

action send_invalid(body from invalid placed or not_json) {
  do sqs send any m on orders with body body
  afterwards m in invalid
}

// SQS delivers a placement: at least once, in any order, perhaps with others in one receive. The service
// sends a shipment for each line of a reserved order, and deletes the placement once they are all in the
// shipments queue.
action placement(m from one of placed_order) {
  do sqs deliver m on orders
  // An order already reserved, by this message or another: nothing is taken, and its shipments are sent
  // again; the FIFO queue drops those it has. The message is deleted once they are all in the queue.
  when placed_order[m] in orders and orders[placed_order[m]]["status"] = "reserved" -> {
    expect deleted (s in sqs.shipments for each s in orders[placed_order[m]]["shipments"])
    expect sqs send on shipments with body s, group placed_order[m]
      for each s in orders[placed_order[m]]["shipments"]
  }
  // Rejected, or cancelled before or after it was placed.
  when placed_order[m] in orders -> expect deleted true
  // Every line's quantity is available: the stock is taken, and a shipment sent for each line.
  when (l["sku"] in stock and l["quantity"] <= stock[l["sku"]]) for each l in placed_lines[m] -> {
    // Deleted exactly when every shipment of the order is in the shipments queue.
    expect deleted (s in sqs.shipments for each s in placed_shipments[m])
    expect sqs send on shipments with body s, group placed_order[m] for each s in placed_shipments[m]
    afterwards stock[l["sku"]] becomes stock[l["sku"]] - l["quantity"] for each l in placed_lines[m]
    afterwards orders[placed_order[m]] becomes {
      "status": "reserved",
      "lines": placed_lines[m],
      "shipments": placed_shipments[m],
    }
  }
  otherwise -> {
    expect deleted true
    afterwards orders[placed_order[m]] becomes {
      "status": "rejected",
      "lines": placed_lines[m],
      "shipments": [],
    }
  }
}

// A cancellation that comes before its placement is remembered, and the placement ignored.
action cancellation(m from one of cancelled_order) {
  do sqs deliver m on orders
  when cancelled_order[m] not in orders -> {
    expect deleted true
    afterwards orders[cancelled_order[m]] becomes {"status": "cancelled", "lines": [], "shipments": []}
  }
  when orders[cancelled_order[m]]["status"] = "reserved" -> {
    expect deleted true
    afterwards stock[l["sku"]] becomes stock[l["sku"]] + l["quantity"]
      for each l in orders[cancelled_order[m]]["lines"]
    afterwards orders[cancelled_order[m]]["status"] becomes "cancelled"
  }
  otherwise -> {
    expect deleted true
    afterwards orders[cancelled_order[m]]["status"] becomes "cancelled"
  }
}

// Anything else is deleted and changes nothing, and the service goes on receiving.
action invalid_message(m from one of invalid) {
  do sqs deliver m on orders
  expect deleted true, within 1s
}
```

How each bug in the slice is found:

| Bug | What the framework draws | What fails |
|---|---|---|
| `duplicate-reserve` | `set_stock`, `place`, its delivery, its delivery again, `get_stock` | `get_stock`'s response |
| `cancel-before-place` | `cancel` and `place` for one order, their deliveries, `get_order` | `get_order`'s response |
| `first-of-batch` | two `place`, delivered in one receive, `get_order` of the second | `get_order`'s response |
| `content-dedup` | `set_stock`, two `place` of the same SKU and quantity, their deliveries | the second delivery's `deleted`: its shipment is not in the queue |
| `poison-stops-consumer` | `send_invalid` with text, its delivery | the service is not done within 1 s: `timeout` |

### How faults will fit

Faults are left to a record of their own, but the specification above is written so that it does not
change when they come. It states outcomes over what the infrastructure holds, not the faults that led to
them: the service must try to send each shipment, and deletes the placement exactly when they are all in
the queue. Faults only add choices. With them, the same text finds the three bugs this slice leaves out:

| Bug | With faults | What fails |
|---|---|---|
| `delete-before-send` | both sends fail | `deleted`: deleted, though the shipments are not in the queue |
| `failed-entries-ignored` | the entry fails once | `deleted`, as above |
| `skip-seen-messages` | both sends fail, the visibility timeout passes, the message is delivered again | the delivery again does not send: the shipment's line is not matched, `effect` |

A rule of an HTTP action can depend on the infrastructure in the same way, such as a request answered
`503` exactly when the message it publishes is not in the queue. What the record on faults must still
decide: which faults are drawn, what an unanswered call costs in real time, whether and how a
specification assumes some away, and whether it is one record with ADR 0031's faults of imitated
dependencies.

### Rules

- **`dependency <name> { imitate <imitation> on "<host>:<port>" … }`** declares an imitation where the
  service reaches it. Its other entries are the imitation's settings, `<setting> = <value>`, and its
  resources, `<kind> <name> { <setting> = <value> … }`. The checker reports a kind or setting the
  imitation does not have, and a required setting without a value, as for a protocol's settings
  (ADR 0032). Resource names share one namespace with port names, and a dependency's name may not be a
  keyword.
- **`{<dependency>}`** in a string in `command` or `env` stands for the address the service reaches the
  imitation at: in a VM, the one after `imitate … on`; without isolation, the host port the imitation
  listens on. An imitation needs no VM, so `pbt run --no-isolation` runs a specification with one.
- **`do <dependency> <head> on <resource> [with <field> <value>, …]`** is an action's stimulus
  (ADR 0039): one of the imitation's operations. The head is a sequence of the imitation's words and
  slots, up to `on`; the checker matches it against the imitation's declaration, as it does a protocol's
  head. A slot holds an expression, a constant, or `any <name>`, which binds a value the imitation picks,
  such as the message a send creates, for the rest of the action. The framework chooses every such
  action, as it chooses any action:
  - **An operation that does not involve the service**, such as `send`, is performed on the imitation
    directly, and does not fail.
  - **An operation that delivers something to the service**, such as `deliver`, is chosen only when the
    imitation's contract allows it and the service is waiting, and every delivery must be handled: the
    framework applies the action whose head matches and whose arguments' domains hold the values
    delivered, and `pbt check` reports a message that no action, or more than one, would handle. Several
    deliveries in one step, such as messages in one receive, are that many actions, applied in the order
    delivered, each seeing the model as the one before left it. The step ends when the service is done,
    as ADR 0037 decides; then each delivery's `expect` line is checked, and the effect lines of all of
    them together, as the effects of one step.
  - The `expect` lines outside any action apply to neither, since neither has a response from the
    service.
- **After a `do` line on a dependency, as after one on a protocol**, the first `expect` line checks the
  operation's result fields, declared by the imitation, such as `deleted`, and the others are effect lines
  of any kind: calls to this or another imitation, HTTP requests, files. ADR 0021's closed world holds.
  **`within`** on the first line bounds how long the service may take to be done with the step, 5 s
  without it; a service that is not done in time fails with `timeout`, as a request does (ADR 0030).
- **A handle**, such as a message, is a value of its own kind, as a subscription's is (ADR 0034): it can
  be compared, kept in the state and drawn with `one of`, is shown in reports by the imitation's word for
  it and a number, such as `message#0`, and is never sent.
- **`expect <dependency> <head> on <resource> [with <field> <pattern>, …]`** is an effect line, in any
  action, for calls the service made to the imitation. It matches every call that it describes, whatever
  the imitation did with it, so a call and its retry are one line; a call no line matches is an `effect`
  violation. Otherwise ADR 0021's rules for effect lines apply, `for each` included.
- **`<dependency>.<resource>`** reads the imitation's state of a resource. In an action's rules and
  `expect` lines it is read once the step has ended; in an invariant, as it is after the action. For an SQS
  queue it is the list of the bodies of the messages in it, oldest first, those in flight included; a body
  that is JSON is read as its value, any other as text.
- **`in` and `not in` on a list**: whether the list has an element equal to the value.
- **`for each` at the end of an `afterwards` line**, as at the end of an effect line, makes it one line for
  each element. A reservation takes stock for each line of an order. Lines that update the same entry
  contradict each other, as before.

### SQS's declaration, as far as this slice uses it

- Resource kind `queue`, with `name` (by default the block's name), `fifo`, `visibility_timeout`, `delay`,
  `maximum_message_size`, `retention`, `content_based_deduplication` and `deduplication_scope`;
  dependency settings `account` (by default `"000000000000"`) and `region` (by default `"eu-west-1"`).
- Operation `send any <message>`, with fields `body`, `group` and `deduplication`.
- Operation `deliver <message>`, which delivers to the service, with result field `deleted`.
- Observation `send`, for the service's calls that send a message, with fields `body`, `group` and
  `deduplication`.
- State of a queue: the bodies of its messages.
- Choice points drawn in this slice: `batching`, `reordering`, `redelivery` and `early_end` (ADR 0037).

### Out of scope

- **Faults** (above), and any way to assume a choice away. Until then the imitation draws none.
- Dead-letter queues and message attributes, SNS, and a bound on how long a message may wait to be
  delivered.

## Consequences

- Every imitation is used in one shape: a `dependency` block, `do` lines for what pbt does with it,
  effect lines that mirror them for what the service does to it, and `<dependency>.<resource>` for what it
  holds. A user's imitation needs no change to the language, only its declaration.
- This record depends on ADR 0039: without `do`, its operations have no keyword to start with.
- The specification of `fulfilment` does not change when faults are added.
- `fulfilment`'s manifest records `effect` for `content-dedup` and `poison-stops-consumer`, which fail here
  at `deleted` (`response`) and with `timeout`; it changes when the specification is written. The
  manifest's `deliver` step is a `place`, `cancel` or `send_invalid` for each message not sent before, and
  their delivery.
- Without a way to name a value, the order a message places is kept in a state of its own,
  `placed_order`, so that it can be read as `placed_order[m]`; the open question on naming values again.
- If accepted, the open question on messages as effects and as actions is settled for imitated
  infrastructure. New open question: a bound on how long a message may wait to be delivered.
