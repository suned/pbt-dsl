# fulfilment

A warehouse that reserves stock for orders it receives from an Amazon SQS queue, and asks for each reserved
line to be shipped by sending a message to a FIFO queue. It uses the AWS SDK for JavaScript v3, as services
in production do, and finds its queues the way a deployed service does: from its environment. It exercises
what the other entries do not: infrastructure that delivers work to the service without a request, whose
contract allows more than it usually does.

Every planted bug passes the happy path, where each message is delivered once, alone, in the order it was
sent, and every send succeeds. It shows only in behaviour SQS's contract allows beyond that: a message
delivered twice, messages out of order, several messages in one receive, a send that fails, an entry of a
batch that fails alone, a message delivered again after its visibility timeout, a FIFO queue dropping a
message as a duplicate, or a body that is not what the service expects. A queue on a developer's machine,
or a framework that delivers each message once, finds none of them.

## Configuration

The service is started with `node server.js --port <n>`, and reads from its environment:

| Variable | Meaning |
|---|---|
| `AWS_ENDPOINT_URL_SQS` | Where SQS is, such as `http://sqs.test`. The SDK reads it itself. |
| `AWS_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | Read by the SDK. Any values do. |
| `ORDERS_QUEUE_URL` | The orders queue, a standard queue. |
| `SHIPMENTS_QUEUE_URL` | The shipments queue, a FIFO queue whose name ends in `.fifo`. |

The SDK is configured not to retry, so every call below is one request, and the retries SPEC.md states
are the only ones.

## Interface

Request and response bodies are JSON (`application/json`). A failed request answers with
`{"error": <code>}`. A SKU is 1 to 32 of `A-Z a-z 0-9 _ -`; an order id is 1 to 64 of the same.

| Request | Response |
|---|---|
| `PUT /stock/<sku>` with `{"quantity": <n>}` | `200 {"sku": <sku>, "available": <n>}`: sets the quantity available. `400 invalid_quantity` unless the body is an object with exactly `quantity`, an integer from 0 to 1000000. |
| `GET /stock/<sku>` | `200 {"sku": <sku>, "available": <n>}`; a SKU never set has 0 available. |
| `GET /orders/<id>` | `200 {"id": <id>, "status": <status>}`, or `404 not_found` for an order the service has no record of. |

An order's `status` is `reserved`, `rejected` or `cancelled`.

The HTTP interface reflects every message the service has deleted: a message is applied before it is
deleted (below).

## The orders queue

Other services send two kinds of message to the orders queue. A **placement**:

```json
{"type": "placed", "order": "<id>", "lines": [{"sku": "<sku>", "quantity": <n>}, ...]}
```

with 1 to 10 lines, each for a different SKU and a quantity from 1 to 1000. A **cancellation**:

```json
{"type": "cancelled", "order": "<id>"}
```

A message with any other body, including one that is not JSON, one with fields beyond these and one with
`true` for a quantity, is **invalid**. The service deletes it and changes nothing.

### Receiving

The service asks for up to 10 messages at a time, with a wait time of 20 seconds, and applies the messages
it gets one after another, in the order they arrive. Once it has applied every message of a batch, it
deletes those it may delete (below) in one `DeleteMessageBatch`, and then asks for messages again. It asks
again only once it has finished with the previous batch. If a receive fails, it asks again after a second.

### Applying a placement

- **An order the service has no record of** is reserved if every line's quantity is available. The
  quantity of each line is taken from its SKU's stock, the order becomes `reserved`, and its shipments are
  sent (below). Otherwise the order becomes `rejected`, and nothing is taken.
- **An order that is `reserved`**: the placement was delivered again. Nothing is taken, and the order's
  shipments are sent again; the shipments queue drops those it already holds.
- **An order that is `rejected` or `cancelled`**: nothing changes. In particular, a placement that arrives
  after its order's cancellation is ignored.

A placement is deleted, unless it sent shipments and they could not all be sent (below). Then the message is
not deleted, and SQS delivers it again once its visibility timeout (30 seconds) has passed. Applying it
again sends the shipments again.

### Applying a cancellation

- **A `reserved` order** gives back the quantity of each of its lines to its SKU's stock, and becomes
  `cancelled`. Its shipments have already been sent; stopping them is out of scope.
- **A `rejected` order** becomes `cancelled`.
- **A `cancelled` order** does not change.
- **An order the service has no record of** becomes `cancelled`: the cancellation arrived before the
  placement, and the placement will be ignored.

A cancellation is always deleted.

## The shipments queue

For each line of a reserved order the service sends one message to the shipments queue, all in one
`SendMessageBatch`:

```json
{"order": "<id>", "sku": "<sku>", "quantity": <n>}
```

with `MessageGroupId` the order's id, and `MessageDeduplicationId` `<order>:<i>`, where `<i>` is the line's
position in the order, from 0. A call that fails (no answer, a connection closed without an answer, or an
error status) sends none of its entries; a call answered `200` sends the entries listed in `Successful`,
and not those listed in `Failed`. The service sends the entries not sent **once more**, in a second
`SendMessageBatch`. If any is still not sent, the shipments are not all sent.

The queue has content-based deduplication off and deduplicates across the whole queue
(`DeduplicationScope` `queue`), so a message whose deduplication id it has accepted within the last five
minutes is dropped, and answered as sent. Sending a reserved order's shipments again is therefore safe.

## What SQS may do

The service must be correct under everything SQS's contract allows, not only under what SQS usually does:

- **A standard queue delivers at least once, in no particular order.** A message may be delivered again,
  even after it was deleted, and messages arrive in any order, including a cancellation before its
  placement.
- **A receive returns from 1 to 10 messages** when any are visible, not necessarily all that are, and not
  necessarily one.
- **A message received and not deleted** becomes visible again when its visibility timeout ends, and is
  delivered again with a new receipt handle and the same message id.
- **A FIFO queue** drops a message whose deduplication id it accepted within five minutes, and answers that
  it was sent.
- **Any call may fail**: no answer, a closed connection, or a `5xx` status, before or after the queue
  applied it. A `SendMessageBatch` may also answer `200` and list some entries in `Failed`.
- **Other services may send any body** to the orders queue, including one that is not JSON.

## Out of scope

Dead-letter queues and redrive, delay queues, message attributes, extending a message's visibility while
it is applied, stopping a shipment once it has been sent, several consumers, and concurrent HTTP requests.
