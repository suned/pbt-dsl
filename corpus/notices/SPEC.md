# notices

Notices on topics, as a backend of AWS Lambda functions behind Amazon API Gateway, in Node, with users in
an Amazon Cognito user pool. Users follow topics over a GraphQL API, and hear of notices on the topics they
follow over a GraphQL subscription; other services post notices through an SQS queue. It exercises what
API Gateway and Cognito do around the functions
([ADR 0048](../../docs/adr/0048-imitate-api-gateway-in-front-of-lambda-functions.md),
[ADR 0049](../../docs/adr/0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md)).

Every planted bug passes a test that calls a handler with a hand-written event, or checks a token the test
signed itself. Each shows only in something API Gateway or Cognito does beyond that: a REST API's
authorizer that passes every claim on as text and reads a response without a `statusCode` as a failure, a
WebSocket API that sends a client only what is posted through the Management API and may leave out
`$disconnect`, and tokens a verifier must refuse.

## Services

| Service | Kind | Started with |
|---|---|---|
| `api` | Lambda function, behind the REST API `graphql` | `node runtime.js api.js --variant <name>` |
| `socket` | Lambda function, behind the WebSocket API `ws` | `node runtime.js socket.js --variant <name>` |
| `publisher` | Lambda function, SQS event source on the `notices` queue, one message at a time | `node runtime.js publisher.js --variant <name>` |
| `store` | HTTP service | `node store.js --port <n> --variant <name>` |

`runtime.js` runs a module's `handler` as a Lambda custom runtime does, asking the Runtime API at
`AWS_LAMBDA_RUNTIME_API` for each invocation. Every program accepts every variant, and a planted bug is a
branch in the program it belongs to; an unknown variant stops the program. `store` listens on `127.0.0.1`,
and with port 0 prints `listening on <port>` as its first line. Its packages are installed from
`package-lock.json` by `npm ci`.

The functions read:

| Variable | Meaning |
|---|---|
| `STORE_URL` | Where `store` is. |
| `CONNECTIONS_URL` | The WebSocket API's Management API, `http://<api>.<domain>`, without the stage. |
| `USER_POOL_ID` | `socket`: the user pool whose tokens it takes, `eu-west-1_notices`. |
| `CLIENT_ID` | `socket`: the app client whose tokens it takes, `notices-app`. |

## The deployment

As its Terraform declares it:

- A Cognito **user pool** `eu-west-1_notices`, at Cognito's own address for `eu-west-1`, with two app
  clients that sign users in with a password: `notices-app`, the app's, and `notices-admin`, another app's.
  A user is created by an administrator, with an email that is verified or not.
- A **REST API** `graphql`, stage `default`: `ANY /` and `ANY /{proxy+}` invoke `api` through a Lambda
  proxy integration, behind a Cognito authorizer of the pool, which takes the ID token from
  `Authorization`; `OPTIONS /{proxy+}` is a mock that answers `204` with CORS headers
  (`Access-Control-Allow-Origin: *`, `Access-Control-Allow-Methods: GET,POST,OPTIONS`,
  `Access-Control-Allow-Headers: authorization,content-type`); the gateway's own 4xx answers carry
  `Access-Control-Allow-Origin: *`.
- A **WebSocket API** `ws`, stage `default`: `$connect`, `$disconnect` and `$default` invoke `socket`.
- An SQS queue `notices`, from which `publisher` takes one notice at a time.

## api

A GraphQL API (`schema.graphql`) over `POST /graphql`, with the caller's claims from the authorizer.

| Operation | Result |
|---|---|
| `mutation { follow(topic: $topic) }` | `true`, and the caller follows the topic, if the caller's email is verified (`email_verified`); otherwise `null`, with an error at `["follow"]` whose `extensions.code` is `FORBIDDEN`. |
| `query { follows }` | The topics the caller follows. |

A body that is not JSON is answered `400`. Every answer has `Access-Control-Allow-Origin: *`.

## socket

Speaks `graphql-transport-ws` to each client of the WebSocket API, posting everything it sends through the
Management API.

- `$connect` accepts a client that asks for the subprotocol `graphql-transport-ws`, and chooses it.
- `connection_init` carries the client's ID token as `payload.authorization`. `socket` takes only an ID
  token of the pool, for `notices-app`, signed with RS256 by one of the keys at the pool's issuer,
  `https://cognito-idp.eu-west-1.amazonaws.com/eu-west-1_notices/.well-known/jwks.json`, whose issuer is
  the pool's and which has not expired. It acknowledges such a client with `connection_ack`, and keeps its
  connection with the token's user. Any other token closes the connection, through the Management API.
- `subscribe` with `subscription { noticePosted { topic text } }` subscribes the connection;
  `complete` ends its subscription. `ping` is answered with `pong`.
- `$disconnect` forgets the connection.

## publisher

For each notice `{"topic": <text>, "text": <text>}`, posts a `next` with `{"noticePosted": <notice>}` to
every subscribed connection whose user follows the notice's topic. A connection that answers `410` has
gone, whether or not `$disconnect` came: `publisher` forgets it, and goes on to the others. It succeeds,
so that the message is deleted, once every subscriber has been posted to.

## store

Holds, in memory, who follows which topic, and each connection's user and subscription.

| Request | Response |
|---|---|
| `PUT /follows/<user>/<topic>` | `204`: the user follows the topic. |
| `GET /follows/<user>` | `200` with the topics the user follows. |
| `PUT /connections/<id>` with `{"user": <user>}` | `204`: a connection of that user, not subscribed. |
| `GET /connections/<id>` | `200` with `{"user": …, "subscription": …}`, or `404`. |
| `PUT /connections/<id>/subscription` with `{"id": <id>}`, `DELETE` the same | `204`: the connection's subscription, or none. `404` for a connection it does not have. |
| `DELETE /connections/<id>` | `204`: the connection is forgotten. |
| `GET /connections` | `200` with every connection, `{"id": …, "user": …, "subscription": …}`, in the order they were made. |

## Planted bugs

| Variant | In | What it does |
|---|---|---|
| `claim-types` | api | compares `email_verified` with `true`; the authorizer passes `"true"`, so no one may follow a topic |
| `status-left-out` | api | refuses a body that is not JSON without a `statusCode`, which a REST API answers `502` |
| `ack-in-response` | socket | returns `connection_ack` as its result instead of posting it, so no client is acknowledged |
| `stale-stops-fanout` | publisher | fails at the first connection that answers `410`, so the notice is not deleted and later subscribers hear nothing |
| `signature-unchecked` | socket | checks a token's claims, not its signature |
| `alg-from-header` | socket | takes the algorithm from the token's header: `none` needs no signature, and HS256 is checked with the key's PEM as the secret |
| `issuer-prefix` | socket | accepts any issuer under the region's Cognito address, and fetches its keys |
| `any-client` | socket | does not check a token's audience |

`test_variants.js` checks the entry itself: it plays API Gateway, Cognito and SQS around the handlers, and
replays each minimal case of `expected.json` against the correct variant and the bug.
