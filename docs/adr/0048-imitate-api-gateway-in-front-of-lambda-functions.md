# 0048. Imitate API Gateway in front of Lambda functions

- **Status:** Accepted
- **Date:** 2026-11-09
- **Deciders:** project owner
- **Related:** [0021](0021-effects-in-the-dsl.md), [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md), [0033](0033-graphql-in-the-dsl.md),
  [0034](0034-graphql-subscriptions-in-the-dsl.md), [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0041](0041-run-several-services-together.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0044](0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [0047](0047-imitate-eventbridge-and-route-between-imitations.md),
  [0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md),
  [open questions: API gateways in front of services](../open-questions.md#protocol-adapters),
  [identity providers](../open-questions.md#virtualization-layer),
  [loading adapters](../open-questions.md#protocol-adapters)

## Context

[ADR 0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md) runs AWS Lambda functions and reaches
them through a function URL or an SQS event source, and [ADR 0047](0047-imitate-eventbridge-and-route-between-imitations.md)
through EventBridge. Most functions that answer users are reached through Amazon API Gateway instead. A
common shape is a GraphQL backend for a mobile and web app:

- a **REST API** whose `ANY /` and `ANY /{proxy+}` routes invoke one function through a Lambda proxy
  integration, behind a **Cognito user-pool authorizer**, with `OPTIONS` answered by a **mock
  integration** and the gateway's own 4xx and 5xx answers given CORS headers;
- a **WebSocket API** whose `$connect`, `$disconnect` and `$default` routes invoke a second function, which
  speaks `graphql-transport-ws` to the client;
- a third function, invoked by an SQS event source with events from other services, that publishes them to
  subscribers by posting to their connections through the **API Gateway Management API**
  (`POST @connections/{id}`), and removes a connection that answers `410 Gone`.

Every function in it passes a unit test that calls its handler with a hand-written event. What breaks it
is what API Gateway does around the function:

- A REST API sends payload format **1.0**, not the function URL's 2.0. Header names keep the client's case,
  a repeated header's last value is in `headers` and all of them in `multiValueHeaders`, and a Cognito
  authorizer's claims arrive in `requestContext.authorizer.claims` **as text**, so `email_verified` is
  `"true"`, not `true`. A response without a `statusCode` is answered `502`, where a function URL answers
  `200`.
- The gateway answers some requests itself and never invokes the function: `401` for a missing, malformed
  or expired token, `403` `Missing Authentication Token` for a path no route matches, `504` when the
  integration takes longer than its timeout (29 s), and a mock route's fixed answer.
- On a WebSocket API, the function's response to an invocation is **not sent to the client** unless the
  route has a route response; everything a client receives is posted through the Management API, by any
  function that has the connection's id. A function that returns `connection_ack` instead of posting it
  works in a unit test and never acknowledges a client.
- **`$disconnect` is best effort.** A client that goes away may never cause one, and a post to its
  connection then answers `410`. A publisher that stops at the first `410` starves every subscriber after
  it, and only a gateway that sometimes leaves out `$disconnect` shows it.

[ADR 0025](0025-control-the-service-s-infrastructure-within-its-contract.md) wants these under the
framework's control, as choices that replay and shrink where the contract leaves room, and enforced where
it does not. The open question on API gateways in front of services asks where such an API is declared,
since its routes lead to several functions and it is neither a service nor a platform resource, whether
its routes are stated in the specification, and what the authorizer gives the function.

A specification must be able to say:

1. **that an API is in front of functions**: its kind (REST, WebSocket, HTTP), its stage, its routes and
   what each invokes or answers, its authorizers, and its own answers' headers;
2. **that clients reach it**: actions send requests and open GraphQL subscriptions to it, and other
   services find its address;
3. **that functions reach it**: the Management API, at the address the functions are given;
4. **who the caller is**: the user pool whose tokens an authorizer accepts, and the claims it passes on;
5. **what its contract leaves open**, such as a `$disconnect` that never comes.

## Options considered

1. **What kind of component the gateway is.**
   - (a) **A resource of the function's platform**, such as a `route` beside `url` in `platform lambda`,
     since a gateway route, like a function URL, is an entry point that turns HTTP into invocations. It fits
     one REST API in front of one function. It does not fit a WebSocket API: its connections are posted to
     by functions that no route reaches, so it is something the functions use, not only a way in. Nor does
     it fit a mock route, which reaches no function, or the routes of one API spread over several
     functions' blocks, where a reader cannot see which route wins.
   - (b) **Run an emulator's gateway**, as [ADR 0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md)
     runs DynamoDB: `dependency … { run "<image>" … }` with a setup that creates the APIs. An emulator's
     gateway (LocalStack, floci) invokes functions through its own Lambda emulation, which ADR 0043 turned
     down (its option 1 b): the framework would no longer start and stop environments, invocations would
     not replay, and the translation would be the emulator's habits, not the contract. By ADR 0045's own
     test it is a case for imitating: what reaches the functions is delivery, and a `$disconnect` that never
     comes is room in the contract that a local gateway never uses.
   - (c) **An imitation** (ADR 0037) with resources that clients connect to, which invokes functions
     through their platforms. Clients, the functions behind it, and the functions that post to it all meet
     one component, which holds the connections and the routes. It goes in a `dependency` block, where ADR
     0045 puts every piece of infrastructure whichever way it is played.
2. **Where routes are declared.**
   - (a) In each function's `platform` block, naming the API, as an `event_source` names a queue.
   - (b) **In the gateway's `dependency` block, each naming what it invokes**, as API Gateway has them:
     routes and integrations are resources of an API in AWS, as event source mappings are resources of
     Lambda. Each thing goes where AWS puts it, so a reader who knows the deployment finds it where they
     expect, and the API's route table, with its precedence, its mock routes and each route's authorizer,
     is read in one place. Stated in the specification, as ADR 0047 states a bus's rules, until the open
     question on the deployment description as the source of truth is decided.
3. **How an API's routes and authorizers are written.**
   - (a) **Flat, each naming its API**: `route proxy { api = graphql … }`, as ADR 0047's `target` names its
     `rule` and Terraform's `aws_apigatewayv2_route` names its API. Resources stay `<kind> <name> { … }` in
     every `dependency` and `platform` block.
   - (b) Inside the API, `rest_api graphql { route proxy { … } }`. The nesting would show the ownership,
     but it would be the only place in the language where a resource holds resources.
4. **How actions reach an API.**
   - (a) Operations of the imitation, `do api_gateway request …`. But a client speaks HTTP or GraphQL to
     the gateway, and every protocol, its fields and its checks would have to be written again.
   - (b) **Request lines name the API**, `do graphql … to gateway.graphql`, as they name a port, a function
     URL, or a run dependency (ADR 0045). Protocols are unchanged, and a GraphQL subscription opened
     `to gateway.ws` is ADR 0034's subscription. A specification whose function moves from a function URL
     to API Gateway changes the target of its request lines, since a client then connects to something
     else, and nothing more.
5. **What a function posts to a connection.**
   - (a) An observation of the imitation, with an effect line for every post (ADR 0038). Every post is
     also what a client receives, which the specification already states as an event on its
     subscription, so every post would be stated twice.
   - (b) **No observation: what a client receives is checked by the client's protocol**, as events on its
     subscription. A post that reaches no client, such as one to a connection that has gone, is seen in
     what the functions do next.
6. **How a client goes away.**
   - (a) Only at the end of a test case. Then no test case has a connection gone while others remain.
   - (b) An operation of the gateway, `do api_gateway disconnect …`. But it is the client that goes, and
     the gateway's part is only what it does about it.
   - (c) **An operation of the client's protocol, `do graphql disconnect s`**, beside ADR 0034's `close`:
     the client closes the subscription's WebSocket, without `complete`. A service on `server` sees the
     socket close; behind a gateway, whether `$disconnect` follows is the gateway's choice.
7. **What a Cognito authorizer checks a token against.**
   - (a) A Cognito run from an image (floci), ADR 0045's way. ADR 0045 itself argues against it: a local
     identity provider issues only valid tokens, and the bugs are in the tokens a service should refuse.
     An imitation also does no I/O, so the gateway could not read the run Cognito's keys.
   - (b) Nothing: the token is decoded, and its expiry, issuer and audience checked, but not its
     signature. Self-contained, but it accepts forged tokens, which the conformance check against API
     Gateway would find, and specifications write tokens as long constants.
   - (c) No token: the action gives the claims as values, and the authorizer passes them on, as the open
     question on API gateways suggests. It reaches the function's authorization without signing anything,
     but nothing about tokens is tested, neither the authorizer's refusals nor a function that checks the
     token itself, as a WebSocket function behind `$connect` must.
   - (d) **A user pool of an imitated identity provider.** The authorizer names a pool of a Cognito
     imitation, as an event source names a queue, and checks each token against that pool as API Gateway
     does. The Cognito imitation issues tokens with claims drawn as values, and serves the pool's keys to
     services that check tokens themselves; it is a record of its own. A test reaches the function's
     authorization with tokens the pool issued, and the gateway's refusals with tokens it did not.
8. **The imitation's name.** AWS's product name alone, as `sqs`, `eventbridge` and `lambda` are (ADR 0043),
   written as names are in the language: **`api_gateway`**. A prefix or namespace for AWS declarations
   stays with the open question on loading adapters.

## Decision

1 (c), 2 (b), 3 (a), 4 (b), 5 (b), 6 (c), 7 (d) and 8. The framework imitates **API Gateway**: a
`dependency` block with `imitate api_gateway` declares APIs, and the routes, authorizers and gateway
responses of each. Actions send requests and open subscriptions to an API by naming it in a request line.
A route invokes a function through its platform, as a function URL does, and translates in each direction
as API Gateway does. An authorizer checks tokens against a user pool of an imitated Cognito. Functions post
to WebSocket connections through the Management API, which the imitation serves, and whether a client that
goes away causes a `$disconnect` is a choice.

The Cognito imitation is decided in a record of its own, [ADR 0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md) (proposed): its user pools and app clients, how a
specification gets a token for a user with the claims it draws, its keys, and the operation an authorizer
uses to check a token. This record needs only that a user pool can be named and can check a token.

### `notices` in the proposed syntax

The worked example is a proposed corpus entry, `notices`, in the shape above: users follow topics over a
REST API and hear of notices on them over a WebSocket API, and other services post notices through an SQS
queue. `store` is a plain service that stands in for the functions' table, as in `referrals`. The `cognito`
dependency and the tokens are written as `…` here; [ADR 0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md) fills them in.

```text
// Notices on topics (SPEC.md): api answers GraphQL queries and mutations behind a REST API; socket speaks
// graphql-transport-ws behind a WebSocket API; publisher takes notices other services send to a queue and
// posts them to every subscriber who follows their topic. store holds follows, connections and
// subscriptions.
service api {
  …
  env STORE_URL = "http://{store.api}"

  platform lambda {
    handler = "api.handler"
  }
}

service socket {
  …
  env STORE_URL = "http://{store.api}"
  env CONNECTIONS_URL = "http://{gateway.ws}"
  env COGNITO_URL = "http://{cognito}"

  platform lambda {
    handler = "socket.handler"
  }
}

service publisher {
  …
  env STORE_URL = "http://{store.api}"
  env CONNECTIONS_URL = "http://{gateway.ws}"

  platform lambda {
    handler = "publisher.handler"

    event_source notices {
      queue = sqs.notices
      batch_size = 1
    }
  }
}

service store {
  …

  platform server {
    port api = 8080
  }
}

protocol graphql {
  schema = "schema.graphql"
  subscription_endpoint = "/"
}

dependency sqs {
  imitate sqs at "sqs.test:80"

  queue notices
}

// A user pool and its app client: the Cognito record decides how.
dependency cognito {
  …
}

// The app's two APIs, as its Terraform declares them.
dependency gateway {
  imitate api_gateway at "execute-api.test:80"

  rest_api graphql {
    stage = "default"
  }

  authorizer users {
    api = graphql
    type = "cognito_user_pools"
    user_pool = cognito.users
  }

  route root {
    api = graphql
    key = "ANY /"
    function = api
    authorizer = users
  }

  route proxy {
    api = graphql
    key = "ANY /{proxy+}"
    function = api
    authorizer = users
  }

  // Browsers ask before they post; the gateway answers, and the function never sees it.
  route preflight {
    api = graphql
    key = "OPTIONS /{proxy+}"
    mock_status = 204
    response_headers = {
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "GET,POST,OPTIONS",
      "Access-Control-Allow-Headers": "authorization,content-type",
    }
  }

  gateway_response cors_4xx {
    api = graphql
    type = "DEFAULT_4XX"
    headers = {"Access-Control-Allow-Origin": "*"}
  }

  websocket_api ws {
    stage = "default"
    route_selection = "$request.body.action"
  }

  route connect {
    api = ws
    key = "$connect"
    function = socket
  }

  route disconnect {
    api = ws
    key = "$disconnect"
    function = socket
  }

  route messages {
    api = ws
    key = "$default"
    function = socket
  }
}

// Each open subscription's token, every topic a user follows, and the notices other services sent.
state listening = empty map
state follows = empty set
state queued = empty map

// ID tokens of the pool: for a user whose email is verified, for one whose email is not, and one that has
// expired. A user is their token in the model. How they are made is the Cognito record's.
random verified = …
random unverified = …
random expired = …
random topics = "btc" or "eth"
random texts = text matching /[a-z ]{1,16}/
random not_json = text matching /[a-z ]{1,8}/

// Only a user whose email is verified may follow a topic.
action follow(token from verified or unverified, topic from topics) {
  do graphql """
    mutation($topic: String!) { follow(topic: $topic) }
  """ to gateway.graphql with variables {"topic": topic}, headers {"Authorization": token}
  when token in unverified -> {
    expect response with
      status 200,
      data {"follow": null},
      errors [{"path": ["follow"], "extensions": {"code": "FORBIDDEN"}, ...}]
  }
  otherwise                -> {
    expect response with status 200, data {"follow": true}
    afterwards {"user": token, "topic": topic} in follows
  }
}

// The gateway refuses an expired token, with its CORS headers, and the function is not invoked.
action follow_expired(token from expired, topic from topics) {
  do http POST "/graphql" to gateway.graphql with
    headers {"Authorization": token},
    body {"query": "mutation($topic: String!) { follow(topic: $topic) }", "variables": {"topic": topic}}
  expect response with
    status 401,
    headers {"Access-Control-Allow-Origin": "*", ...},
    body {"message": "Unauthorized"}
}

action send_invalid(token from verified or unverified, body from not_json) {
  do http POST "/graphql" to gateway.graphql with headers {"Authorization": token}, body body
  expect response with status 400
}

action preflight() {
  do http OPTIONS "/graphql" to gateway.graphql
  expect response with
    status 204,
    headers {
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "GET,POST,OPTIONS",
      "Access-Control-Allow-Headers": "authorization,content-type",
      ...
    }
}

// socket checks the token in connection_init against the pool's keys, as the gateway's WebSocket API has no
// Cognito authorizer.
action subscribe(token from verified or unverified) {
  do graphql """
    subscription { noticePosted { topic text } }
  """ to gateway.ws with init {"authorization": token}
  expect response within 1s with subscription new s
  afterwards listening[s] becomes token
}

// The client goes away without completing its subscription.
action leave(s from one of listening) {
  do graphql disconnect s
  afterwards s not in listening
}

action notice(topic from topics, body from texts) {
  do sqs send new m to sqs.notices with body {"topic": topic, "text": body}
  afterwards queued[m] becomes {"topic": topic, "text": body}
}

// Every subscriber who follows the notice's topic hears of it, as often as it is delivered.
action publish(m from one of queued) {
  do sqs deliver m from sqs.notices
  expect response within 2s with deleted true
  for each s in listening if {"user": listening[s], "topic": queued[m]["topic"]} in follows {
    expect event on s within 1s with data {"noticePosted": queued[m]}
  }
}
```

Nothing in the actions is new except `do graphql disconnect`, and `to gateway.graphql` and `to gateway.ws`
naming an API where a request line has named a port, a function URL or a run dependency. The notices come
from the specification, as from other services; ADR 0047's `new` in an effect line would let `api` send
them instead. The bugs, and what the framework must draw to find each:

| Bug | In | What the framework draws | What fails |
|---|---|---|---|
| `claim-types` | api | `follow` by the verified user | `response`: `FORBIDDEN`; the function compared `email_verified` with `true`, and the claim is `"true"` |
| `status-left-out` | api | `send_invalid` | `response`: `502`, not `400`; the function's refusal of a body that is not JSON has no `statusCode` |
| `ack-in-response` | socket | `subscribe` | `response`: the subscription is refused, unacknowledged; the function returned `connection_ack` as its result instead of posting it |
| `stale-stops-fanout` | publisher | `follow` by the verified user, `subscribe` by them twice, `leave` the first with no `$disconnect`, `notice`, `publish` | `deleted`: the post to the connection that went answered `410`, the function failed, and a subscription after it heard nothing |

`claim-types` and `status-left-out` need payload 1.0, the authorizer's claims and the REST API's reading of
a response; `ack-in-response` needs the WebSocket API's handling of a function's result;
`stale-stops-fanout` needs the gateway's choice to leave out a `$disconnect`.

### Rules

- **`dependency <name> { imitate api_gateway at "<host>:<port>" … }`** declares the gateway. Its resources
  are its APIs, `rest_api`, `websocket_api` and `http_api`, and the `route`, `authorizer` and
  `gateway_response` resources that each name their API with `api = <api>`. `pbt check` checks them
  against the declaration, and that an authorizer or route names an API of the right kind and an
  authorizer of the same API.
- **An API is an entry point.** A request line reaches it as `to <dependency>.<api>`, and another
  service's `command` or `env` writes `"{<dependency>.<api>}"`, which stands for its address. In a VM, that
  is the API's name under the host after `at`, at its port (`ws.execute-api.test:80`), which the VM's
  network passes to the imitation; without isolation, a host port of its own. A request line's path is the
  path on the API's own domain, without the stage, as a client sees it behind a custom domain.
- **A route** has a `key`, in API Gateway's form for its API: `"<METHOD> <path>"` with `ANY`,
  `{<name>}` and `{<name>+}` on a REST or HTTP API, and `$connect`, `$disconnect`, `$default` or a value of
  the route selection expression on a WebSocket API. On a REST API a key stands for a resource and its
  method, which Terraform declares as two. A route has either a **`function`**, a service on `lambda`,
  which it invokes through a Lambda proxy integration, or a **`mock_status`**, which it answers itself,
  with `response_headers` and no body. Which route a request takes follows API Gateway's precedence: a
  path without parameters before one with, a parameter before a greedy one, a method before `ANY`.
- **A function a route names is invoked through its platform**, as through a function URL (ADR 0043):
  one environment, a `new_environment` choice before the invocation, the function's `timeout`, and the
  report's departures. A function on `lambda` needs a `url`, an `event_source`, a `target` that names it
  (ADR 0047), or a route that names it. A route's `timeout` (`29s`, at most the API's limit) is the
  gateway's: past it, the client is answered `504` and the invocation goes on until the function's own
  timeout, as on API Gateway. Both are measured on the host.
- **An authorizer** names its `user_pool`, a pool of an imitated Cognito dependency, and takes the token
  from its `header`. A token the pool would not accept, as the Cognito record decides, is answered `401`
  `{"message": "Unauthorized"}`, and the function is not invoked. A token it accepts gives its claims, each
  as text, in `requestContext.authorizer.claims`.
- **The Management API** is served at each WebSocket API's address, `"{<dependency>.<api>}"`, on
  `/@connections/{id}` and `/<stage>/@connections/{id}`: `POST` sends its body to the connection's client as
  one message, `GET` describes the connection, and `DELETE` closes it. A connection that has closed answers
  `410` `GoneException`. Any credentials are accepted, and signatures are not checked.
- **A client's WebSocket.** Opening one invokes `$connect` with the upgrade's headers and query; an answer
  other than `2xx` refuses the upgrade with its status. Each message invokes the route its route selection
  expression picks, or `$default`. A function's result is sent to the client only on a route with
  `respond = true`. A client that closes, or a connection a function deletes, invokes `$disconnect`, or not
  (below). The gateway closes a connection that has been idle for 10 minutes, or open for 2 hours, on the
  service's clock (ADR 0020), as API Gateway does.
- **`do graphql disconnect <handle>`** closes the subscription's WebSocket from the client's side, without
  `complete`, and gets no response. It works against any service, not only a gateway: a service on
  `server` sees its socket close. This amends ADR 0034, whose `close` keeps the connection open.
- **What a function posts is checked by the client's protocol**: an event on a subscription, as ADR 0034
  decides. Posts are not observations, and need no effect line. A post that comes when no subscription's
  action expects it is an event no line takes, as before.
- **The step ends** when, besides the rules of ADR 0037, ADR 0041, ADR 0043 and ADR 0047, no client request
  waits for a route, no invocation the gateway made is running, and no `$connect` or `$disconnect` is
  pending. An open WebSocket is not work.
- **A request the imitation does not implement**, such as a call to API Gateway's control plane, is an
  `imitation` finding (ADR 0037).

### API Gateway's declaration

| | |
|---|---|
| Settings | `region` (`"eu-west-1"`), `account` (`"000000000000"`) |
| Resource `rest_api` | `stage` (`"default"`) |
| Resource `websocket_api` | `stage` (`"default"`), `route_selection` (`"$request.body.action"`) |
| Resource `http_api` | `stage` (`"$default"`) |
| Resource `route` | `api` (required); `key` (required); `function`, a service on `lambda`, or `mock_status`, an integer; `response_headers`, an object, for a mock; `authorizer`, an authorizer of the same API; `timeout` (`29s`); `respond` (`false`), on a WebSocket API |
| Resource `authorizer` | `api` (required); `type`, `"cognito_user_pools"` on a REST API, `"jwt"` on an HTTP API (required); `user_pool`, a pool of an imitated Cognito dependency (required); `header` (`"Authorization"`) |
| Resource `gateway_response` | `api` (required); `type`, API Gateway's name for the answer it changes, such as `"DEFAULT_4XX"`, `"UNAUTHORIZED"` or `"INTEGRATION_TIMEOUT"` (required); `headers`, an object, added to that answer |
| Choice points | `disconnect`, when a client closes or a connection is deleted: `$disconnect` invoked, or not; and through each function, its platform's own |

**A REST API** invokes its function with payload format 1.0: `resource`, `path`, `httpMethod`, `headers`
with the names as the client sent them and a repeated header's last value, `multiValueHeaders`,
`queryStringParameters` and `multiValueQueryStringParameters`, `pathParameters`, `stageVariables` (`null`),
`requestContext` with the resource path, method, stage, a request id, `identity.sourceIp` and, behind an
authorizer, `authorizer.claims`, `body`, and `isBase64Encoded` (`false`). It answers with the response's
`statusCode`, `headers` and `multiValueHeaders`, and `body`. A response that is not JSON with an integer
`statusCode`, and a function error, are answered `502` `{"message": "Internal server error"}`. A path no
route matches is answered `403` `{"message": "Missing Authentication Token"}`; a route past its timeout,
`504` `{"message": "Endpoint request timed out"}`.

**A WebSocket API** invokes its function with `requestContext`'s `routeKey`, `eventType` (`CONNECT`,
`MESSAGE` or `DISCONNECT`), `connectionId`, `messageId`, `domainName`, `stage`, `apiId`, `requestId`,
`connectedAt` and `identity.sourceIp`; `headers`, `multiValueHeaders` and `queryStringParameters` on
`$connect`; `body` and `isBase64Encoded` on a message; and `disconnectStatusCode` and `disconnectReason` on
`$disconnect`. A message over 32 KB in one frame, or 128 KB in all, closes the connection, as API
Gateway does.

**An HTTP API** invokes its function with payload format 2.0, as a function URL does (ADR 0043), with
`routeKey`, `pathParameters` and, behind a `jwt` authorizer, `requestContext.authorizer.jwt.claims`, and
reads its response as a function URL's is read.

Value 0 of `disconnect` is a `$disconnect` invoked within the step in which the client closed; a report
shows the other as `(no $disconnect)` on the step's line. Throttling and faults of the Management API are
left to the record on faults of imitated infrastructure, as SQS's and EventBridge's are.

### What the imitation interface gains

ADR 0047 gave imitations references to other dependencies' resources and to services, and forwards: at
the end of a step, an imitation hands something on, and the target's result does not come back. A gateway
needs an answer before it can answer its client, and has clients other than the services. This record
adds, for any imitation:

- **Entry points.** A resource kind may be one. The framework then accepts clients' connections on each
  such resource, from request lines and from services, and passes their requests to `handle` with the
  resource and whether the client is the specification or a service.
- **Invocations.** While handling a request, an imitation may ask the framework to invoke a function it
  refers to, with a payload, and hold the request. The framework invokes it through its platform, so the
  platform's choices apply, and tells the imitation the outcome (a result, a function error, a timeout) in
  a new call, `resume`, after which it answers. This is a forward whose result comes back during the step.
- **Calls to another imitation.** While handling a request, an imitation may perform an operation of a
  resource it refers to that does not involve the service, and use its result at once: the authorizer asks
  the user pool whether it accepts a token, and for its claims. Both imitations are values on the host,
  so this is a call between them, made by the framework in its order, and choices drawn by the target are
  drawn in that order.
- **Sessions.** An entry point may accept an upgrade to a session that the imitation holds, such as a
  WebSocket. The framework passes it each message and the session's end, and the imitation may send
  messages on it and close it, from any call. WebSocket framing is the server direction of ADR 0034's
  `websocket` adapter.

The Lambda side of an invocation is the same as a function URL's, and the payload translations live beside
it, in the crate both use.

### Out of scope

- **The Cognito imitation**, decided in its own record (above).
- **Lambda authorizers**, `REQUEST` and `TOKEN`, which invoke a function for a policy and cache it for a
  time: the cache is a choice on the service's clock, and comes in a record of its own.
- **Other integrations**: HTTP proxy to a service on `server`, AWS service integrations (such as sending to
  SQS without a function), and VPC links. A route's `function` has room for siblings, as an EventBridge
  target's `queue` and `function` are.
- **Mapping templates (VTL)**, request validation and models, API keys and usage plans, IAM authorisation
  and resource policies, stage variables, binary media types, caching, and canary stages.
- **Throttling, and faults of the Management API**, as above.
- **Routes taken from the deployment description**, such as Terraform or an OpenAPI document with API
  Gateway's extensions, which stays with the open question on the deployment description as the source of
  truth.
- **An emulator's gateway run as a check of fidelity.** The conformance check of ADR 0037 runs against
  API Gateway itself, in an account set aside for it, as ADR 0043's does against Lambda; an emulator is a
  copy of the thing being checked.

### Order of work

1. Entry points and invocations in the interface. A REST API with proxy and mock routes and gateway
   responses, without isolation. `status-left-out` is found.
2. Sessions, the `websocket` adapter's server direction, a WebSocket API, the Management API, the
   `disconnect` choice, and `do graphql disconnect`. `ack-in-response` and `stale-stops-fanout` are found,
   with tokens the corpus's `socket` accepts unchecked until the Cognito imitation exists.
3. With ADR 0049: calls to another imitation, and the Cognito authorizer. `claim-types` is found,
   and `socket` checks tokens against the pool's keys.
4. In VMs: each API's address passed through the VM network, and the Management API reached from a
   function's VM.
5. An HTTP API with a `jwt` authorizer.

## Consequences

- A backend of Lambda functions behind API Gateway can be specified as its clients see it, with the
  gateway's translations, its own answers, its authorizer's claims and its WebSocket connections in the
  test, and its functions unchanged.
- The gateway is a dependency, not part of a function's platform: a function's `service` block does not
  say it is behind one, and the gateway's block names every function it reaches. Request lines name the
  API, so moving a function from a function URL to API Gateway changes their target.
- ADR 0037's interface grows by entry points, invocations, calls between imitations and sessions, after
  ADR 0047's references and forwards. Imitations that clients connect to, rather than only services, become
  possible for others too, such as an Application Load Balancer in front of functions.
- ADR 0043 is amended: a function may be reached by a gateway route alone, and its platform invokes it for
  the gateway as for its own entry points. ADR 0034 is amended by `do graphql disconnect`.
- The authorizer depends on a Cognito imitation, which comes in a record of its own and before the
  authorizer is built. A REST API without an authorizer, and the WebSocket API, do not wait for it.
- A service that is given the Management API's endpoint as `https://…` meets the open question on TLS to
  dependencies; one given a host to which it adds the scheme needs a change to accept `http`. The same
  holds for a service that finds the pool's keys at Cognito's own `https://` address, which the Cognito
  record must face.
- If accepted, `corpus/notices` is added, in Node as the shape it comes from is, with a self-check that
  plays the gateway in each direction. Its `store` stands in for a table; a later step can run DynamoDB
  for it as ADR 0045 does for `notes`.
- If accepted, the open question on API gateways in front of services is settled for API Gateway in front
  of Lambda functions, and leaves HTTP integrations to services on `server`.
