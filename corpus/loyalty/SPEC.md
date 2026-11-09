# loyalty

A shop's orders and its loyalty programme, three Go services that talk through an Amazon EventBridge bus,
as services built around a bus are in production. `orders` takes orders, dispatches their parcels and
publishes what happens to each order. The carrier publishes each parcel it delivers, and a rule routes those
events to `orders`' inbox queue. A second rule invokes the Lambda function `loyalty` asynchronously with
every large order delivered or refunded, and `loyalty` awards or revokes points in `ledger`. It exercises
what the other entries do not: rules that route by pattern, an input transformer, a queue that a bus fills,
asynchronous invocation with its retries, and a chain of services in which each event one service puts is
handed on to the next ([ADR 0047](../../docs/adr/0047-imitate-eventbridge-and-route-between-imitations.md)).

Every planted bug passes a test in which each event is put once and arrives once, in order, at once. Each
shows only in something EventBridge, SQS or Lambda's contract allows beyond that: a call of more than ten
entries refused as a whole, an event delivered twice, events out of order, an invocation that failed and
is retried, or an event delivered late.

## Services

| Service | Kind | Started with |
|---|---|---|
| `orders` | HTTP service; puts events on the bus, and polls its inbox queue | `orders --port <n> --variant <name>` |
| `loyalty` | Lambda function, the target of the `outcomes` rule, invoked asynchronously | `loyalty --variant <name>` |
| `ledger` | HTTP service | `ledger --port <n> --variant <name>` |

Each is a Go program in a directory of its own, built with `go build`; `loyalty`'s program is its
`bootstrap`, for the `provided.al2023` runtime. Every service accepts every variant, and a planted bug is a
branch in the service it belongs to. `orders` and `ledger` listen on `127.0.0.1`, and with port 0 print
`listening on <port>` as their first line.

`orders` uses the AWS SDK for Go v2 and reads:

| Variable | Meaning |
|---|---|
| `AWS_ENDPOINT_URL_EVENTBRIDGE` | Where EventBridge is, such as `http://events.test`. |
| `AWS_ENDPOINT_URL_SQS` | Where SQS is. |
| `AWS_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | As every AWS SDK reads them. |
| `EVENT_BUS_NAME` | The bus it puts events on: `shop`. |
| `INBOX_QUEUE_URL` | Its inbox queue, such as `http://sqs.test/000000000000/orders-inbox`. |

`loyalty` finds the Lambda Runtime API at `AWS_LAMBDA_RUNTIME_API`, as every runtime does, and `ledger` at
`LEDGER_URL`.

An id of an order, a customer or a parcel is 1 to 32 of `A-Z a-z 0-9 _ -`. Bodies are JSON. A failed
request answers with `{"error": <code>}`.

## The bus

Every event `orders` puts on the `shop` bus has the source `shop.orders`:

| Detail type | Detail | When |
|---|---|---|
| `ParcelDispatched` | `{"order", "parcel"}` | for each parcel of an order taken |
| `OrderDelivered` | `{"order", "customer", "total"}` | once every parcel of an order has arrived |
| `OrderRefunded` | `{"order", "customer", "total"}` | when a delivered order is refunded |

The carrier puts `ParcelDelivered` events with the source `carrier.parcels` and the detail
`{"order", "parcel"}`. The deployment has two rules, as its Terraform declares them:

- **`parcels`** matches `{"source": [{"prefix": "carrier."}], "detail-type": ["ParcelDelivered"]}`, and its
  target is the inbox queue, with an input transformer that makes each message's body
  `{"order": <detail.order>, "parcel": <detail.parcel>}`.
- **`outcomes`** matches `{"source": ["shop.orders"], "detail-type": ["OrderDelivered", "OrderRefunded"],
  "detail": {"total": [{"numeric": [">=", 100]}]}}`, and its target is `loyalty`, which Lambda invokes
  asynchronously with the event's envelope: `version`, `id`, `detail-type`, `source`, `account`, `time`
  (when it was put, as `2030-01-01T00:00:00Z`), `region`, `resources` and `detail`. Lambda retries a failed
  invocation twice, and then sends the event to the `loyalty_failed` queue.

## orders

| Request | Response |
|---|---|
| `PUT /orders/<id>` with `{"customer", "total", "parcels"}` | `201 {"id", "status": "dispatched"}` once a `ParcelDispatched` event for each parcel is on the bus. `total` is an integer of at least 1, and `parcels` 1 to 20 distinct parcel ids. `409 exists` for an id taken; `400 invalid_order` for anything else; `503 unavailable` if an event could not be put, and the order is not taken. |
| `GET /orders/<id>` | `200 {"id", "status"}`, or `404 not_found`. |
| `POST /orders/<id>/refund` | `200 {"id", "status": "refunded"}` once its `OrderRefunded` event is on the bus. `409 not_delivered` for an order that is not `delivered`; `404 not_found`; `503 unavailable` as above, and the order is not refunded. |

An order's status is `dispatched`, then `delivered`, then perhaps `refunded`.

`PutEvents` takes at most ten entries in a call, so `orders` puts an order's parcels ten at a time, and
checks each answer's `FailedEntryCount`.

`orders` long-polls its inbox, and handles each message in the order received. A message is a parcel that
**arrived**. It changes nothing, and is deleted, unless its order is `dispatched`, the parcel is one of the
order's, and the parcel has not arrived before. Otherwise the parcel is recorded as arrived; once every
parcel of the order has arrived, the order is `delivered` and its `OrderDelivered` event put. The message
is deleted once that is done. If the event could not be put, the parcel is not recorded and the message is
left to be delivered again. A body that is not such an object is deleted and changes nothing.

## ledger

Holds each enrolled customer's points as entries. An entry is
`{"id", "customer", "points", "expires_at"}`, `expires_at` being in seconds since the Unix epoch and left
out of an entry that does not expire. A customer's balance is the sum of their entries' points.

| Request | Response |
|---|---|
| `PUT /customers/<customer>` | `200 {"customer", "balance"}`: enrols the customer with a balance of 0, or answers an enrolled one as they are. `400 invalid_customer`. |
| `GET /customers/<customer>` | `200 {"customer", "balance"}`, or `404 not_found`. |
| `POST /entries` with an entry | `201` with the entry: records it. An id already recorded is answered `200` with the entry recorded under it, and records nothing. `409 not_enrolled` for a customer not enrolled; `400 invalid_entry` for anything else. An id is 1 to 64 of `A-Z a-z 0-9 _ -`. |
| `GET /entries/<id>` | `200` with the entry, or `404 not_found`. |

## loyalty

Invoked with an `OrderDelivered` event, `loyalty` **awards** the order's total as points, in an entry
`award-<order>` that expires 365 days after the event's `time`, unless the order has an award or a
revocation already.

Invoked with an `OrderRefunded` event, it **revokes** the award: an entry `revoke-<order>` of minus the
order's total, unless the order has a revocation already. A refund that comes before its award records
`revoke-<order>` with 0 points, which keeps the award from being made when it comes.

When the ledger answers `409 not_enrolled`, the invocation fails, so that Lambda retries it; the customer
may have enrolled by then. Any other event changes nothing.

## What the infrastructure may do

The services must be correct under everything the contracts allow:

- **EventBridge delivers to each target at least once, in no order, and perhaps late.** An event may reach
  the inbox, or `loyalty`, twice; events reach a target in any order; and an event may arrive long after
  it was put.
- **`PutEvents` refuses a call of more than ten entries** as a whole, and an entry may fail on its own.
- **SQS delivers at least once and in no particular order**, as `fulfilment`'s SPEC.md says.
- **Lambda invokes a function asynchronously at least once**, perhaps again after it succeeded, and retries
  a failed invocation after at least a minute, and then after at least two more.
- **A new execution environment for any invocation**, as `referrals`' SPEC.md says.

## Out of scope

Faults of calls to EventBridge or SQS, the `loyalty_failed` queue's contents, the expiry of points,
concurrent invocations, and anything about parcels beyond their arrival.
