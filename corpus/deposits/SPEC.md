# deposits

Deposits into one balance, paid through a third-party payment provider that reports outcomes in signed
webhooks, with product analytics sent on the side. It exercises what the other entries do not: a
dependency whose answers matter, that acts on the service without being asked, and that fails.

Every planted bug passes the happy path, where every payment is accepted and succeeds, every event is
delivered once, in order and signed, and analytics answer. It shows only in behaviour the provider's
contract allows beyond that: a webhook delivered twice, events out of order, event ids that do not sort by
time, a request applied and its answer lost, a declined payment, a forged webhook, or analytics that are
down. A framework that answers the service's requests with a fixed success finds none of them.

## Interface

Request and response bodies are JSON (`application/json`). Deposit ids are text chosen by the service; an
id is never returned for two deposits. Amounts are integers in øre. A failed request answers with
`{"error": <code>}`.

| Request | Response |
|---|---|
| `POST /deposits` with `{"amount": <amount>}` | `201` or `202 {"id": <id>, "amount": <amount>, "status": <status>}`, below |
| `GET /deposits/<id>` | `200 {"id": <id>, "amount": <amount>, "status": <status>}`, or `404 not_found` |
| `GET /balance` | `200 {"balance": <sum of the amounts of every succeeded deposit>}` |
| `POST /webhooks/provider` with an event (below) | `204` with no body, or `400 invalid_signature` |

A deposit's `status` is `pending`, `succeeded` or `failed`. `succeeded` and `failed` are final: once a
deposit has one, it never changes.

### Creating a deposit

The body must be an object with exactly the field `amount`, an integer from 1 to 1000000; otherwise the
answer is `400 invalid_amount`, and the service does not call the provider. `true` is not an integer.

Otherwise the service records the deposit as `pending`, then asks the provider to create a payment intent
for it (below), with the deposit's id as the idempotency key and in the intent's metadata. If the call
fails (no answer within 1 s, a connection closed without an answer, or a `5xx` or `429` status), the
service calls once more, with the same idempotency key and body. Then:

- **the provider accepted** the intent: `201` with `status` `pending`;
- **the provider declined** it (`402`): `201` with `status` `failed`;
- **both calls failed**: `202` with `status` `pending`. The service does not know whether the provider
  created the intent; a later webhook settles the deposit if it did.

The service creates **at most one payment intent for each deposit**.

### Webhooks

The provider notifies the service of events at `POST /webhooks/provider`. The service:

1. answers `400 invalid_signature`, and changes nothing, unless the `Provider-Signature` header is valid
   (below);
2. finds the deposit named in the event's `data.object.metadata.deposit`. If there is none, it answers
   `204` and changes nothing;
3. applies the event, then answers `204`:
   - `payment_intent.processing` changes nothing;
   - `payment_intent.succeeded` makes a `pending` deposit `succeeded`, and adds its amount to the balance;
   - `payment_intent.payment_failed` makes a `pending` deposit `failed`.

   An event for a deposit that is already `succeeded` or `failed` changes nothing. So does an event the
   service has seen before.

### Analytics

The service sends `POST /capture` to the analytics host with `{"event": "deposit_created", "properties":
{"amount": <amount>, "status": <status>}}` after it has created a deposit, and `{"event":
"deposit_succeeded", "properties": {"amount": <amount>}}` when a deposit succeeds. The body and the
answer do not matter. **Analytics never affect a response**: if the analytics host does not answer within
1 s, refuses the connection or answers with an error, the service goes on as if it had answered.

## The payment provider

The service is started with `--provider http://<host>:<port>`, `--provider-secret <secret>` and
`--analytics http://<host>:<port>`. The part of the provider's API it uses, and the provider's contract:

### Creating a payment intent

`POST /v1/payment_intents` with the header `Idempotency-Key: <key>` and the body
`{"amount": <amount>, "currency": "dkk", "metadata": {"deposit": <id>}}`. The provider answers:

- `200 {"id": <intent id>, "amount": <amount>, "currency": "dkk", "status": "processing", "metadata":
  {...}}`: the intent is created;
- `402 {"error": {"type": "card_error", "code": "card_declined"}}`: the payment is declined, and no intent
  is created.

**Idempotency.** A second request with a key the provider has already applied gets the first request's
answer, and creates nothing. A key is applied once the provider has answered, or would have answered, `200`
or `402`.

**Faults.** The provider may also not answer within the service's timeout, close the connection without an
answer, or answer `500`, `503` or `429`. It may do any of these **after it has applied the request**: the
intent is then created though the service never sees the answer.

**Intent ids** are `pi_` followed by 1 to 24 letters and digits, unique, in no particular order.

### Events

For each intent it creates, the provider emits a `payment_intent.processing` event at once, and later
exactly one of `payment_intent.succeeded` and `payment_intent.payment_failed`.

An event is sent as `POST /webhooks/provider` with the body

```json
{"id": "<event id>", "type": "<type>", "data": {"object": {"id": "<intent id>", "amount": <amount>,
 "currency": "dkk", "status": "<processing, succeeded or requires_payment_method>",
 "metadata": {"deposit": "<deposit id>"}}}}
```

and the header `Provider-Signature: t=<unix seconds>,v1=<signature>`. The signature is the lowercase hex
HMAC-SHA256, keyed with the provider secret, of the bytes `<unix seconds>.` followed by the body exactly as
sent. A header that is missing, malformed or carries another signature is not valid. The timestamp is not
checked against the clock.

**Delivery** is at least once and in no particular order. Each event emitted may be delivered any number
of times, at any time after it is emitted, and events may arrive in any order, including a
`processing` event after the intent's final event. Any answer other than `2xx` makes the provider deliver
the event again later.

**Event ids** are `evt_` followed by 1 to 24 letters and digits, unique, in no particular order. In
particular, an event emitted later need not have an id that sorts after an earlier one.

## Out of scope

Refunds, several currencies, customers and accounts, a timestamp tolerance on signatures, reconciling a
deposit whose intent was never created, and concurrent requests.
