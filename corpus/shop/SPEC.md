# shop

A shop made of three services that call each other over HTTP: **checkout** takes orders, and for each one
reserves stock with **inventory** and charges the customer with **payments**. It exercises what the other
entries do not: several of the team's own services run together, each from its own image, in two
languages (checkout in Node, inventory and payments in Python, each with only its standard library).

Every planted bug is invisible from any one service's own interface. Each lives in a part of a service
that only another service calls, or shows only in a service other than the one the request went to: an
order placed at checkout that leaves inventory's stock or payments' balance wrong, or a price changed at
inventory that checkout does not see. A specification that tests the services one at a time, each with
the others answering as a stand-in, finds none of them unless the stand-ins and the services agree on
more than their interfaces say.

## The services

Each service is a separate program, started with `--port <n>` (0 picks a free port and prints
`listening on <port>`) and `--variant <name>`. **Every service accepts every variant of the entry**, and a
bug is a branch in the service it belongs to; an unknown variant makes any of them exit with a non-zero
status. Checkout is also started with `--inventory http://<host>:<port>` and `--payments
http://<host>:<port>`, the addresses at which it reaches the other two.

Request and response bodies are JSON (`application/json`). A failed request answers with
`{"error": <code>}`. SKUs and accounts are text of 1 to 32 characters from `A-Z`, `a-z`, `0-9`, `_` and
`-`. Amounts and prices are integers in øre.

The **public** requests are those a client or an operator sends; the others are sent only by checkout.

## inventory

The units available of each SKU, its price, and the reservations checkout makes against them.

| Request | Response |
|---|---|
| `PUT /stock/<sku>` with `{"quantity": <q>, "price": <p>}` (public) | `200 {"sku": <sku>, "available": <q>, "price": <p>}`, or `400 invalid_stock` |
| `GET /stock/<sku>` (public) | `200 {"sku": <sku>, "available": <units>, "price": <price>}`, or `404 not_found` if it was never set |
| `POST /reservations` with `{"order": <id>, "sku": <sku>, "quantity": <q>}` | below |
| `DELETE /reservations/<id>` | `204`, below |

- **Setting stock** needs an object with exactly `quantity`, an integer from 0 to 1000000, and `price`, an
  integer from 1 to 100000, for a valid SKU. It sets the units available and the price, whatever was
  reserved before.
- **A reservation** for an SKU that was never set answers `404 not_found`. One for more units than are
  available answers `409 out_of_stock` and takes nothing. Otherwise the units are taken from those
  available, and the answer is `201 {"order": <id>, "sku": <sku>, "quantity": <q>}`. A second reservation
  for the same order gets the first's answer and takes nothing.
- **Releasing** a reservation that is held returns its units to those available. Releasing one that was
  already released, or that does not exist, changes nothing. Both answer `204`.

## payments

Customers' accounts, and the charges and refunds checkout makes against them.

| Request | Response |
|---|---|
| `PUT /accounts/<account>` with `{"balance": <b>}` (public) | `200 {"account": <account>, "balance": <b>}`, or `400 invalid_balance` |
| `GET /accounts/<account>` (public) | `200 {"account": <account>, "balance": <balance>}`, or `404 not_found` |
| `POST /charges` with `{"order": <id>, "account": <account>, "amount": <a>}` and `Idempotency-Key: <key>` | below |
| `POST /refunds` with `{"order": <id>}` | below |

- **Setting a balance** needs an object with exactly `balance`, an integer from 0 to 10000000.
- **A charge** to an account that does not exist answers `404 unknown_account`; one for more than the
  balance answers `402 insufficient_funds`. Otherwise the amount is taken from the balance, the charge is
  recorded for the order, and the answer is `201 {"order": <id>, "account": <account>, "amount": <a>}`.
  A charge whose `amount` equals the balance succeeds.
- **Idempotency.** A charge with a key payments has already answered gets that answer again, and changes
  nothing. A charge without a key is always new.
- **A refund** of an order with no charge answers `404 not_found`. Otherwise every charge of the order not
  yet refunded is added back to its account, and the answer is `200 {"order": <id>, "amount": <the sum of
  the order's charges>}`. **Refunding is idempotent**: a charge is refunded at most once, however often its
  order is refunded.

## checkout

| Request | Response |
|---|---|
| `POST /orders` with `{"account": <account>, "sku": <sku>, "quantity": <q>}` (public) | below |
| `GET /orders/<id>` (public) | `200` and the order, or `404 not_found` |
| `POST /orders/<id>/cancel` (public) | `200` and the order, or `404 not_found` |

An order is `{"id": <id>, "account": <account>, "sku": <sku>, "quantity": <q>, "amount": <price × q>,
"status": "placed" or "cancelled"}`. Order ids are text chosen by checkout; an id is never returned for two
orders.

### Placing an order

The body must be an object with exactly `account`, `sku` and `quantity`, a valid account and SKU and an
integer from 1 to 100; otherwise the answer is `400 invalid_order`, and checkout calls nothing. Otherwise
checkout:

1. asks inventory for the SKU's **current price** (`GET /stock/<sku>`). If inventory has none, the answer
   is `404 unknown_sku`. The amount is the price times the quantity, at the time of the order;
2. **reserves** the quantity for a new order id. If inventory answers `409`, the answer is
   `409 out_of_stock`, and nothing is charged;
3. **charges** the amount to the account, with the order id as the idempotency key. If payments refuses
   (`404` or `402`), checkout **releases the reservation**, and the answer is `404 unknown_account` or
   `402 insufficient_funds`;
4. records the order as `placed`, and answers `201` with it.

So an order that is refused leaves every service as it was, and one that is placed has taken its units
from inventory and its amount from the account.

**A charge that fails** (no answer within 1 s, a connection closed without an answer, or a `5xx` or `429`)
is sent once more, with the **same idempotency key** and body. Payments may have applied the first one; the
key makes the second get its answer instead of charging again. At most one call of an order fails; more
failures, and failures of calls to inventory, are out of scope.

### Cancelling an order

Checkout releases the order's reservation and asks payments to refund the order, sets its status to
`cancelled`, and answers `200` with it. It does both **every time**, also for an order already cancelled,
and relies on releasing and refunding being idempotent: a second cancellation changes nothing.

## Out of scope

Several SKUs in one order, partial fulfilment, failures of calls other than a charge, more than one
failure in an order, concurrent requests, and anything that happens without a request.
