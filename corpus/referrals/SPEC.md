# referrals

A referral programme run as two AWS Lambda functions, in Go with `aws-lambda-go`, as services built from
functions are in production. A user who signs up through another user's link is owed a reward on their
first filled order, and so is the user who shared the link. One function answers users through a
function URL; the other is invoked by an SQS event source with the events of signups and filled orders.
Two plain HTTP services stand in for what the functions use: `store` for the table that holds every
referral, and `bank` for the service that pays rewards. It exercises what the other entries do not: a
service that does not listen on a port, but asks the Lambda platform for work, and whose correctness
depends on what the platform's contract allows.

Every planted bug passes a test that calls the function the way a handler is called in a unit test: with
the event as written, one message at a time, in an environment that lives as long as the test. Each shows
only in something the Lambda platform does beyond that: a new execution environment between two
invocations, several messages in one invocation and the way a partial failure is reported for them, an
invocation stopped at its timeout, header names in lower case, or a response that is not a function URL
response.

## Services

| Service | Kind | Started with |
|---|---|---|
| `api` | Lambda function, function URL | `api --variant <name>` |
| `events` | Lambda function, SQS event source on the `events` queue | `events --variant <name>` |
| `store` | HTTP service | `store --port <n> --variant <name>` |
| `bank` | HTTP service | `bank --port <n> --variant <name>` |

Each is a Go program in a directory of its own, built with `go build`; a function's program is its
`bootstrap`, for the `provided.al2023` runtime. Every service accepts every variant, and a planted bug is
a branch in the service it belongs to. `store` and `bank` listen on `127.0.0.1`, and with port 0 print
`listening on <port>` as their first line.

The functions find the Lambda Runtime API at `AWS_LAMBDA_RUNTIME_API`, as every runtime does, and read:

| Variable | Meaning |
|---|---|
| `STORE_URL` | Where `store` is, such as `http://127.0.0.1:4001`. |
| `BANK_URL` | Where `bank` is. |

A user id is 1 to 32 of `A-Z a-z 0-9 _ -`. Bodies are JSON. A failed request answers with
`{"error": <code>}`.

## bank

Stands in for the service that pays rewards. It holds a balance for each open account, in whole kroner.

| Request | Response |
|---|---|
| `PUT /accounts/<user>` | `200 {"user": <user>, "balance": <n>}`: opens the account with a balance of 0, or answers an open one as it is. `400 invalid_user` for a user id that is not one. |
| `GET /accounts/<user>` | `200 {"user": <user>, "balance": <n>}`, or `404 not_found` for an account that is not open. |
| `POST /grants` with `{"user": <user>, "amount": <n>, "transaction_id": <text>}` | `201` with the grant: credits the amount. `409 account_not_ready` for an account that is not open. A transaction id already credited is answered `200` with the grant it was credited for, and credits nothing. `400 invalid_grant` for anything else. |

## store

Stands in for the table that holds the referrals: a function keeps nothing between invocations. It keeps
JSON objects by key.

| Request | Response |
|---|---|
| `GET /items/<key>` | `200` with the item, or `404 not_found`. |
| `PUT /items/<key>` with an object | `200` with the item: writes it. With `If-None-Match: *`, `412 exists` for a key that has an item, which is not changed. |

## The referral

A user has at most one referral, the first one recorded for them:

```json
{"user": "<user>", "sharer": "<user>", "reward": "<state>", "sharer_reward": "<state>"}
```

`reward` is the user's own reward of 100, and `sharer_reward` the sharer's of 50. Each is
`awaiting_first_trade` until it is paid, and then `granted`.

## api

A function URL, through which a user reads their own referral. The user is named by the `X-User` header,
as a gateway in front of the function would set it.

| Request | Response |
|---|---|
| `GET /referrals/<user>` | `200` with the referral; `404 not_found` for a user who has none; `403 forbidden` unless `X-User` is the user. |
| Anything else | `404 no_route` |

## events

The function is invoked with batches of messages from the `events` queue, a standard queue, and reports
the messages it could not apply as batch item failures (`ReportBatchItemFailures`). It applies the
messages of a batch one after another, in the order given.

A **signup**:

```json
{"type": "signed_up", "user": "<user>", "ref": "<user>" | null}
```

records a referral for the user, with the user who shared the link (`ref`) as its sharer and both rewards
awaiting the first trade, unless `ref` is `null` or the user themselves, or the user already has a
referral. A signup delivered again therefore changes nothing.

A **filled order**:

```json
{"type": "order_filled", "user": "<user>"}
```

pays every reward of the user's referral that is still awaiting the first trade: first the user's own,
with transaction id `referral-grant-<user>`, then the sharer's, with `referral-sharer-<user>`. Each is
recorded as `granted` once the bank has credited it. A filled order for a user with no referral, or whose
rewards are both paid, changes nothing; so does one delivered again.

If the bank refuses a reward because the account is not open, the message is reported as a failure: SQS
delivers it again once its visibility timeout has passed, and the reward is paid then if the account has
been opened. A reward already paid is not paid again: the referral says `granted`, and the bank credits a
transaction id once.

A message with any other body, including one that is not JSON and one with fields beyond these, is
**invalid**: it is not reported as a failure, and changes nothing.

## What the Lambda platform may do

The functions must be correct under everything Lambda's contract allows:

- **A new execution environment for any invocation.** Lambda may stop an environment between two
  invocations and start another, which runs the function's initialisation again: nothing kept in memory
  survives. It always does after an invocation that timed out or whose process exited.
- **Several messages in one invocation**, up to the event source's batch size. The poller deletes every
  message of the batch that is not reported as a failure. A response that names a failure by anything
  other than the message id of one of the batch's messages fails the whole batch, and so does an error or
  a timeout: no message is deleted.
- **An invocation is stopped at the function's timeout**, and fails.
- **A function URL** gives header names in lower case, and answers with the `statusCode`, `headers` and
  `body` of the function's response. A response that is JSON without a `statusCode` is answered `200`, with
  the JSON as its body. A function error is answered `502`.
- **SQS delivers at least once and in no particular order**, as `fulfilment`'s SPEC.md says.

## Out of scope

Concurrent invocations and several environments at once, asynchronous invocation and its retries, the
sharer's own validity, campaigns and caps, and the function URL's IAM authorisation (requests are taken
as authorised).
