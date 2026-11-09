# 0043. Run every service on a platform, and add AWS Lambda

- **Status:** Accepted; amended by [0044](0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md) and [0047](0047-imitate-eventbridge-and-route-between-imitations.md) (asynchronous invocation, a function as a rule's target)
- **Date:** 2026-11-05
- **Deciders:** project owner
- **Related:** [0010](0010-package-suts-as-oci-images.md), [0012](0012-syntax-of-the-dsl-version-1.md), [0013](0013-run-configuration.md),
  [0020](0020-time-in-the-dsl.md), [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0030](0030-resources-in-the-dsl.md), [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0039](0039-mark-an-action-s-stimulus-with-do.md),
  [0040](0040-make-the-dsl-s-syntax-consistent.md), [0041](0041-run-several-services-together.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer)

## Context

Many backends are not servers. A service deployed as AWS Lambda functions has no process that listens on
a port: each function is a program that, once initialised, asks the Lambda platform for an invocation,
handles its event, posts the result, and asks again. The events are what the platform makes of what
happened: an HTTP request in the shape of the function URL or gateway in front of it, a batch of messages
its poller received from a queue, records from a database stream, a scheduled event. A team that builds
its backend this way, typically in Go with `aws-lambda-go`, often has two or three functions per service:
one behind a function URL for its API, one invoked by an SQS event source with the events of other
services, sharing a DynamoDB table and calling other services over HTTP.

The framework cannot test such a service today. [ADR 0013](0013-run-configuration.md) starts a process and
waits for its ports to accept connections; a function never listens, and would be reported as never
ready. [ADR 0038](0038-imitated-infrastructure-in-the-dsl.md) delivers messages to a service that asks the
SQS imitation for them; a function never asks, since Lambda's poller does that and invokes the
function with what it got. The open question on services packaged as serverless functions asks whether
the framework speaks the function runtime's own interface or the image carries an adapter, and how one
service exposes several entry points.

Lambda's contract also allows more than a developer's machine shows, and services rely on less than it
allows at their peril. A function may be started in a new execution environment for any invocation, which
loses everything it kept in memory. It may be given several messages in one invocation, and how it reports
the ones it could not apply decides which are deleted: a report Lambda cannot match to a message fails the
whole batch. An invocation is stopped at the function's timeout, and its environment discarded. A function
URL gives header names in lower case, and answers JSON without a `statusCode` as `200`. A unit test that
calls the handler with a hand-written event, one message at a time, sees none of this. These are the
choices ADR 0025 wants under the framework's control, replayed and shrunk.

[`corpus/referrals`](../../corpus/referrals/SPEC.md) is the worked example: a referral programme as two Go
functions with `aws-lambda-go`. `api` answers users through a function URL; `events` is invoked by an SQS
event source with signups and filled orders, records referrals, and pays a reward to the referred user and
one to the user who shared the link when the referred user's first order fills. Two plain services stand
in for what the functions use: `store` for their table, and `bank` for the service that pays. Its six
bugs pass a unit test of each handler, and each shows only in something the platform does.

A specification must be able to say:

1. **that a service runs on Lambda**, with its function's settings, and without a change to its code or
   image;
2. **its entry points**: a function URL that actions and other services send HTTP requests to, and an SQS
   event source through which an imitated queue's messages reach it;
3. **what Lambda's contract allows**, as choices: a new environment, several messages in an invocation, an
   invocation stopped at its timeout.

A service that listens on ports is run on a platform too, though no specification says so: the framework
starts a process, connects to it on the ports it listens on, and takes it as ready when they accept
connections (ADR 0013). A function URL is the same kind of thing as a port, an entry point that actions
name, reached the other way round. A specification should say how every service runs in one form, so that
a reader sees it for each service, and a Lambda function is not an exception to a rule that is written
nowhere.

## Options considered

1. **How the framework runs a function.**
   - (a) The image carries an adapter that makes it a server, such as AWS's Lambda Web Adapter, or the
     service has a local mode of its own. The function's code would change, or not be tested: the
     translation between HTTP and events, where two of `referrals`' bugs are, would be the adapter's, and a
     Go program built around `lambda.Start` has no such mode.
   - (b) AWS's Runtime Interface Emulator, which ships in AWS's base images, invoked through its HTTP
     endpoint. A test tool: one environment, invoked one event at a time, with no function URL and no
     event sources, so the framework would still build every event and read every result. It hides the
     boundary the contract is about: when an environment starts, and when it is replaced.
   - (c) **The framework serves the Lambda Runtime API** (`AWS_LAMBDA_RUNTIME_API`), as Lambda does. Every
     runtime speaks it: a custom runtime's `bootstrap`, AWS's runtime interface clients for Node, Python
     and Java, and functions packaged as images. The function's own program asks the framework for
     invocations; the framework sees its initialisation, every invocation and its result, and starts and
     stops its environments.
2. **Where the specification says it.**
   - (a) A `dependency lambda` block, since the platform is, on the wire, something the function asks for
     work, as it asks SQS for messages in `fulfilment`. But to its author the function is the service, and
     Lambda is how it runs, not something it uses. Actions would act on the dependency rather than the
     service.
   - (b) Settings of the language's own in the `service` block, such as `runtime = "lambda"` and
     `function_url api`. Words for one platform in the language, which ADR 0038 rules out for
     imitations.
   - (c) **A block inside the `service` block, `platform lambda { … }`**, whose settings and resources are
     the platform's, declared as data as an imitation's are (ADR 0037). Its shape is a `dependency`
     block's: `<keyword> <name> { <setting> = <value> … <kind> <name> { … } }`, and ADR 0035's
     `protocol graphql on admin { … }` puts a block about how the framework talks to the service in the
     same place. Another platform is another declaration.
   - **Its name.** The name after `platform` is the declaration's, as the name after `imitate` is an
     imitation's, and follows it: AWS's product name alone, `lambda`, as `imitate sqs` is. Prefixing this
     one alone, `aws_lambda` beside `sqs`, would give one specification two ways of naming; prefixing every
     AWS declaration, `aws_lambda` and `aws_sqs`, or giving them a namespace, `aws.lambda` and `aws.sqs`,
     is a choice for every declaration the framework ships at once. Names can clash only when users write
     declarations of their own (ADR 0037), so it is decided with the open question on loading adapters and
     imitations the framework does not ship.
3. **How a function URL is named and reached.**
   - (a) A port with no number, `port public`. But nothing listens, and a port's number is the service's
     (ADR 0012).
   - (b) **A resource of the platform, `url public`, named as a port is**: actions reach it with
     `to api.public`, and other services with `"{api.public}"` (ADR 0041). Every request line stays as
     it is; a service that moves from a server to a function URL changes its `service` block only.
4. **How messages reach a function.**
   - (a) An action of its own for an invocation, `do lambda invoke …`. It would split one thing by which
     part of the framework does it: the user thinks "pbt delivers the message", whether a consumer polls or
     Lambda polls for it (ADR 0038, ADR 0039).
   - (b) **An event source names an imitated queue, `event_source events { queue = sqs.events … }`, and
     `do sqs deliver` is unchanged.** The platform's poller is a client of the imitation, as Lambda's is
     of SQS: it receives, invokes the function with what it got, and deletes what the function did not
     report as failed. `deleted` means the same as in `fulfilment`, and a specification does not change
     when a consumer moves to Lambda.
5. **Several entry points.** ADR 0013 gives a service one port.
   - (a) One function with several entry points, which Lambda allows: a function URL and event sources
     on one function, as resources of its `platform` block.
   - (b) Several functions, as several `service` blocks (ADR 0041), each its own program, as each is its
     own deployment on Lambda, sharing infrastructure and not memory.
   - Both are needed, and neither excludes the other: **(a) and (b)**.
6. **Services that listen on ports.**
   - (a) As today: `port` lines in the `service` block, and a service with no `platform` block runs as a
     server. Nothing changes for any specification, but the way most services run is the one not written
     down, and `port` is a word of the language that only one way of running uses. Allowing an explicit
     `platform server { … }` as well would give it two forms.
   - (b) **Every service names its platform**: a service that listens runs on a built-in platform,
     `server`, and its `port` lines move into `platform server { … }`. One concept for how every service
     runs, its entry points always inside it, and nothing implied. Every specification changes, but only
     by moving its `port` lines into a block, which is mechanical.
   - The name: **`server`**, since what sets it apart is that the service listens and the framework
     connects. `process` would fit a function as well, which is a process too; `listener` is right, but is
     not what such a service is called; `container` and `host` say where it runs, not how it is reached.

## Decision

1 (c), 2 (c), 3 (b), 4 (b), 5 (a) and (b), and 6 (b). Every `service` block names the platform its
service runs on: `server` for a service that listens on ports, as every service does today, and `lambda`
for an AWS Lambda function. The framework plays the Lambda platform for a service whose `service` block has
a `platform lambda` block: it serves the Runtime API to the service's unchanged
program, turns requests to a function URL into invocations, invokes it with batches from an imitated SQS
queue through an event source, and makes what Lambda's contract leaves open a choice of the test case.

### `referrals` in the proposed syntax

```text
// A referral programme of two Lambda functions and two services they use (SPEC.md): api answers users
// through a function URL; events records signups and pays rewards from an SQS queue; store holds the
// referrals and bank pays the rewards.
service api {
  image = "public.ecr.aws/lambda/provided:al2023@sha256:ca6c7b9e8d09041cf1d48d8caacdcad27215ca3266e4fde8ce7f5f2ccb5c2113"
  layer "bin" at "/var/task"
  workdir = "/var/task"
  command = ["./api"]
  env STORE_URL = "http://{store.api}"

  platform lambda {
    url public
  }
}

service events {
  image = "public.ecr.aws/lambda/provided:al2023@sha256:ca6c7b9e8d09041cf1d48d8caacdcad27215ca3266e4fde8ce7f5f2ccb5c2113"
  layer "bin" at "/var/task"
  workdir = "/var/task"
  command = ["./events"]
  env STORE_URL = "http://{store.api}"
  env BANK_URL = "http://{bank.api}"

  platform lambda {
    timeout = 2s

    event_source events {
      queue = sqs.events
      batch_size = 10
      report_batch_item_failures = true
    }
  }
}

service store {
  image = "public.ecr.aws/lambda/provided:al2023@sha256:ca6c7b9e8d09041cf1d48d8caacdcad27215ca3266e4fde8ce7f5f2ccb5c2113"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./store", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

service bank {
  image = "public.ecr.aws/lambda/provided:al2023@sha256:ca6c7b9e8d09041cf1d48d8caacdcad27215ca3266e4fde8ce7f5f2ccb5c2113"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./bank", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

// Other services send what happened to this queue; only the event source reads it.
dependency sqs {
  imitate sqs at "sqs.test:80"

  queue events
}

// The balance of each open account (bank), and each user's referral (store). The messages other services
// sent: the user and ref of each signup, the user of each filled order, and every message that is neither.
state balances = empty map
state referrals = empty map
state signups = empty map
state fills = empty map
state others = empty set

// Few users, so that referrals, orders and accounts meet. SPEC.md allows any of /[A-Za-z0-9_-]{1,32}/.
random users = text matching /[a-c]/
random any_signup = {
  "type": "signed_up",
  "user": text matching /[A-Za-z0-9_-]{1,32}/,
  "ref": text matching /[A-Za-z0-9_-]{1,32}/ or null,
}
random not_json = text matching /[a-z ]{1,8}/

action open_account(user from users) {
  do http PUT "/accounts/{user}" to bank.api
  when user in balances -> {
    expect response with status 200, body {"user": user, "balance": balances[user]}
  }
  otherwise             -> {
    expect response with status 200, body {"user": user, "balance": 0}
    afterwards balances[user] becomes 0
  }
}

action get_account(user from users) {
  do http GET "/accounts/{user}" to bank.api
  when user in balances -> {
    expect response with status 200, body {"user": user, "balance": balances[user]}
  }
  otherwise             -> expect response with status 404, body {"error": "not_found"}
}

// A user reads their own referral through the function URL; the gateway in front of it names the user.
action get_referral(user from users, viewer from users) {
  do http GET "/referrals/{user}" to api.public with headers {"X-User": viewer}
  when viewer != user    -> expect response with status 403, body {"error": "forbidden"}
  when user in referrals -> expect response with status 200, body referrals[user]
  otherwise              -> expect response with status 404, body {"error": "not_found"}
}

action sign_up(user from users, ref from users or null) {
  do sqs send new m to sqs.events with body {"type": "signed_up", "user": user, "ref": ref}
  afterwards signups[m] becomes {"user": user, "ref": ref}
}

action fill_order(user from users) {
  do sqs send new m to sqs.events with body {"type": "order_filled", "user": user}
  afterwards fills[m] becomes user
}

action send_invalid(body from invalid any_signup) {
  do sqs send new m to sqs.events with body body
  afterwards m in others
}

action send_text(body from not_json) {
  do sqs send new m to sqs.events with body body
  afterwards m in others
}

// The event source delivers a signup: at least once, in any order, perhaps with others in one invocation.
// The first referral recorded for a user is theirs.
action signup(m from one of signups) {
  do sqs deliver m from sqs.events
  when signups[m]["ref"] = null or signups[m]["ref"] = signups[m]["user"] -> {
    expect response with deleted true
  }
  when signups[m]["user"] in referrals                                     -> {
    expect response with deleted true
  }
  otherwise                                                                -> {
    expect response with deleted true
    afterwards referrals[signups[m]["user"]] becomes {
      "user": signups[m]["user"],
      "sharer": signups[m]["ref"],
      "reward": "awaiting_first_trade",
      "sharer_reward": "awaiting_first_trade",
    }
  }
}

// A filled order pays every reward of the user's referral that still awaits it, the user's own first. A
// reward the bank refuses, for an account that is not open, leaves the message to be delivered again.
action order_filled(m from one of fills) {
  do sqs deliver m from sqs.events
  when fills[m] not in referrals                                                                             -> {
    expect response with deleted true
  }
  when referrals[fills[m]]["reward"] = "awaiting_first_trade" and fills[m] not in balances                    -> {
    expect response with deleted false
  }
  when referrals[fills[m]]["reward"] = "awaiting_first_trade" and referrals[fills[m]]["sharer"] not in balances -> {
    expect response with deleted false
    afterwards balances[fills[m]] becomes balances[fills[m]] + 100
    afterwards referrals[fills[m]] becomes {...referrals[fills[m]], "reward": "granted"}
  }
  when referrals[fills[m]]["reward"] = "awaiting_first_trade"                                                -> {
    expect response with deleted true
    afterwards balances[fills[m]] becomes balances[fills[m]] + 100
    afterwards balances[referrals[fills[m]]["sharer"]] becomes balances[referrals[fills[m]]["sharer"]] + 50
    afterwards referrals[fills[m]] becomes {...referrals[fills[m]], "reward": "granted", "sharer_reward": "granted"}
  }
  // The user's own reward is paid; the sharer's may not be.
  when referrals[fills[m]]["sharer_reward"] = "granted"                                                      -> {
    expect response with deleted true
  }
  when referrals[fills[m]]["sharer"] not in balances                                                         -> {
    expect response with deleted false
  }
  otherwise                                                                                                  -> {
    expect response with deleted true
    afterwards balances[referrals[fills[m]]["sharer"]] becomes balances[referrals[fills[m]]["sharer"]] + 50
    afterwards referrals[fills[m]] becomes {...referrals[fills[m]], "sharer_reward": "granted"}
  }
}

// Anything else is deleted and changes nothing.
action invalid_message(m from one of others) {
  do sqs deliver m from sqs.events
  expect response with deleted true
}
```

Nothing in the actions is new: `to api.public` is a request line, and `do sqs deliver` is ADR 0038's,
with `deleted` its result field. What is new is the `platform` block in every service, and what the
framework does for `lambda`. `store` and `bank` are as any service is today, with their `port` line moved
into `platform server`. The bugs, and what the framework must draw to find each:

| Bug | In | What the framework draws | What fails |
|---|---|---|---|
| `counter-ids` | events | two accounts, each user referred by the other, both users' orders filled; the second order's delivery in a new environment; `get_account` | `get_account`'s balance: the second grant reused the first one's transaction id, and was not credited |
| `item-id-receipt` | events | a signup and its user's filled order, with no account, delivered in one invocation | the signup's `deleted`: the failure is named by its receipt handle, so the whole batch failed |
| `refusal-deleted` | events | as `item-id-receipt` | the order's `deleted`: the refused reward's message was deleted |
| `poison-hangs` | events | `send_text`, its delivery | `deleted`: the invocation was stopped at its timeout, and nothing was deleted |
| `header-case` | api | `get_referral` of a user with no referral, by that user | `403`, not `404`: the function looked for `X-User`, and a function URL gives `x-user` |
| `status-inferred` | api | as `header-case` | `200`, not `404`: the function returned the error object, which a function URL answers with `200` |

`counter-ids` and `poison-hangs` need the platform's own choices; `item-id-receipt` needs SQS's batching
and the platform's reading of a partial failure; `header-case` and `status-inferred` need the function
URL's translation, in each direction.

### Rules

- **Every `service` block has exactly one `platform <name> { … }` block**, which says how the service runs
  and is reached. Its entries are the platform's settings, `<setting> = <value>`, and its resources,
  `<kind> <name> { <setting> = <value> … }`, which `pbt check` checks against the platform's declaration
  as it checks a dependency's against its imitation's (ADR 0038). A resource that has no settings may leave
  out `{ … }`, here and in a `dependency` block, as `url public` and `queue events` do. A resource whose
  one value is what defines it is written `<kind> <name> = <value>`, as `env` is, and as `port api = 8080`
  has always been.
- **The rest of the `service` block is what runs**: `image`, `layer`, `workdir`, `command`, `env`, and the
  entries that apply on every platform, `ready_timeout` and `memory_limit`. On `lambda`, `command` starts
  the function's program, as the platform would, and `env` adds to what the platform sets.
- **Entry points.** A platform's entry point resources, `port` on `server` and `url` on `lambda`, are
  named with their service in a request line, `to store.api` or `to api.public`, and in another service's
  `command` or `env`, `"{store.api}"` or `"{api.public}"`, which stands for the address at which the entry
  point is reached (ADR 0041). Entry point names are distinct within a service, and ADR 0035's
  `protocol <name> on <entry point> { … }`, if accepted, stays in the `service` block and names an entry
  point of either platform. `"{api}"` alone, in a service's own block, stands for a port's number, and only
  `server` has numbers.
- **An event source** reads an imitated resource, named as `<dependency>.<resource>` is in a `do` line.
  An operation that delivers from that resource, such as `do sqs deliver`, delivers through the event
  source: the platform's poller asks the imitation for messages, invokes the function with them, and
  deletes or keeps each, as Lambda's does. Its result fields are the imitation's, and mean the same as
  for a service that asks itself. A resource read by an event source may not also be read by a service.
- **Readiness** is the platform's. On `server`, every port accepts a connection, as ADR 0013 says. On
  `lambda`, the function is ready once its program, initialised, first asks for an invocation. A
  program that reports an initialisation error, or exits, before that stops the run with its output, as a
  service that never listens does (ADR 0013). The saved state, in a VM, is the initialised environment,
  as Lambda's SnapStart saves one.
- **One environment at a time.** Each function has one execution environment, which handles one
  invocation at a time. Whether an invocation starts a new environment is a choice (below).
- **The step ends** when every function is waiting for an invocation and the poller has nothing to
  deliver, besides ADR 0038's rule for imitations and ADR 0041's for services.
- **Timeouts.** An invocation that has not posted its result within the function's `timeout`, measured on
  the host as ADR 0030's bounds are, is stopped: its environment is discarded, the invocation fails, and
  the next invocation starts a new environment. The deadline the function is given is on the service's
  clock (ADR 0020).
- **Reports** show an invocation on its step's line with the platform's departures, as ADR 0038 shows the
  imitation's: `(new environment)`, `(stopped at its timeout of 2s)`.
- **Without isolation**, the Runtime API listens on a host port and the program runs as a host process,
  as any service does with `--no-isolation`; a new environment is a new process. In a VM, the Runtime API
  is reached at an address the VM's network passes to the host, as an imitation's is.

### What a platform is

The syntax is general and the platform is not. `platform <name> { … }` is the language's, and names no
platform: the settings and resources inside it are the named platform's, and `pbt check` checks them
against its declaration. Two platforms are built into the framework, `server` and `lambda`. Inside the
framework each is written behind a boundary of the shape ADR 0037 gives an imitation, a declaration and
calls, but that boundary is not an interface users can implement, and nothing about it is promised.

A public interface for platforms, as ADR 0032 gives protocols and ADR 0037 gives imitations, is a record
of its own, written when a platform beyond these two is wanted. The two cover both directions: on `server` the
framework connects to the service, and on `lambda` the service connects to the framework and asks for
work. A third, such as Cloud Run or Azure Functions' custom handlers, sits between them: the platform
connects to a server the service runs, but on a port the platform chooses and with environments it starts
and stops as Lambda does. Who connects to whom, whether the service has ports, what an entry point is, and
how environments are started and stopped are what the interface must cover, and are better fixed from
three answers than two. Since the syntax is already general, that record adds no syntax, and a
specification written for this one does not change: `server` and `lambda` become the first
implementations of the interface.

What that record starts from: on the wire, Lambda's platform is almost an imitation. The service is a
client that long-polls it, as it polls SQS in `fulfilment`. A platform may then be ADR 0037's interface
with calls for the service's lifecycle (start an environment, stop one, report readiness), rather than a
third kind of component beside protocols and imitations.

### `server`'s declaration

| | |
|---|---|
| Settings | none |
| Resource `port` | `port <name> = <number>`: the number the service listens on, as ADR 0013's `port` line |
| Choice points | none yet; faults between services (ADR 0041) and replicas (ADR 0025) will be its |

Everything ADR 0013 and ADR 0041 say of ports holds: readiness, `{api}`, `--free-ports`, and one VM for
each service. The framework adds no variables of its own.

### Lambda's declaration

| | |
|---|---|
| Settings | `timeout` (`3s`), `handler` (none), `region` (`"eu-west-1"`) |
| Resource `url` | a function URL; no settings yet |
| Resource `event_source` | an SQS event source mapping, with `queue` (required), `batch_size` (`10`), `report_batch_item_failures` (`false`) |
| Choice points | `new_environment` before an invocation (no, yes); and through the event source, SQS's own (ADR 0037), with at most `batch_size` messages per invocation |

**Environment.** The platform sets the variables Lambda sets, and `pbt check` reports an `env` line that
sets one of them, as Lambda refuses to: `AWS_LAMBDA_RUNTIME_API`; `AWS_LAMBDA_FUNCTION_NAME`, the service
block's name; `AWS_LAMBDA_FUNCTION_VERSION` (`$LATEST`); `AWS_LAMBDA_FUNCTION_MEMORY_SIZE`, the service's
`memory_limit` in MiB, or 128 (ADR 0030); `AWS_REGION` and `AWS_DEFAULT_REGION`, the `region`;
`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`, fixed values standing for an
execution role's; `_HANDLER`, the `handler`, which AWS's runtime interface clients read; `LAMBDA_TASK_ROOT`
(`/var/task`); and `TZ` (`:UTC`). This amends ADR 0013's rule that the framework adds no variables of its
own, for a service on a platform: it adds what the platform adds in production, and no more.

**Invocations.** Each carries `Lambda-Runtime-Aws-Request-Id`, `Lambda-Runtime-Deadline-Ms`,
`Lambda-Runtime-Invoked-Function-Arn` and `Lambda-Runtime-Trace-Id`, as Lambda's do. A result posted to
`…/response` is the function's response; one posted to `…/error`, a program that exits, and an invocation
stopped at its timeout are a function error.

**A function URL** turns an HTTP request into an event in payload format 2.0: `rawPath`, `rawQueryString`,
`queryStringParameters` with repeated parameters joined by commas, `cookies`, `headers` with names in
lower case and repeated headers joined by commas, `requestContext` with the method, path, source address,
a request id and the time on the service's clock, and `body`, as text for a text, JSON, XML or form
content type and base64-encoded otherwise, with `isBase64Encoded`. It answers with the response's
`statusCode`, `headers`, `cookies` and `body`, decoded when `isBase64Encoded`. A response that is JSON
without a `statusCode` is answered `200`, `application/json`, with the response as its body. A function
error is answered `502`.

**An event source** invokes the function with `{"Records": [...]}`, each record with `messageId`,
`receiptHandle`, `body`, `attributes` (`ApproximateReceiveCount`, `SentTimestamp`, `SenderId`,
`ApproximateFirstReceiveTimestamp`, and for a FIFO queue `MessageGroupId`, `MessageDeduplicationId` and
`SequenceNumber`), `messageAttributes`, `md5OfBody`, `eventSource`, `eventSourceARN` and `awsRegion`. After
a function error, no message is deleted. After a response, every message is deleted, unless
`report_batch_item_failures` is set and the response lists `batchItemFailures`: then those not listed are
deleted, unless an `itemIdentifier` is empty, missing, or not the message id of one of the batch's
messages, or the response is not JSON, which fail the whole batch, as Lambda does.

How faithful this is to Lambda is checked as ADR 0037 checks an imitation: the same invocations against
real Lambda, in an account set aside for it, and every answer it gives one the declaration allows.

### Out of scope

- **Concurrency**: several environments at once, which a function has under load. It joins the open
  question on concurrency testing; the `new_environment` choice covers what one environment at a time can
  show.
- **Asynchronous invocation**: EventBridge rules, SNS subscriptions, schedules and S3 notifications, with
  Lambda's retries and destinations for failures. They come with an imitation of EventBridge, whose rules
  route into a function as they do into a queue (the open question on event buses). A team that routes
  EventBridge into SQS, and SQS into a function, is covered by this record.
- **Other event sources**: DynamoDB and Kinesis streams, and Kafka.
- **A function URL's IAM authorisation and CORS.** The framework's requests are taken as authorised.
- **Response streaming, the Extensions API, provisioned concurrency.** A program that registers an
  extension is answered `501`, and the run reports an `imitation` finding, as ADR 0037 reports a request
  an imitation does not implement.
- **Functions deployed as archives**, a zip of a `bootstrap` or of a handler, rather than an image. The
  corpus adds a function's build to a base image with `layer`, which serves until the open question on
  packaging is decided.
- **Other platforms**, such as Google Cloud Run functions or Azure Functions, each a declaration of its
  own, and **a public interface for platforms** that users can implement (above).

### The corpus

`referrals` is the first entry in Go, and the first whose services are built rather than interpreted: its
self-check and the acceptance tests run `go build` into its `bin/`, which is not committed, as `npm ci`
fills a Node entry's `node_modules/`. Its self-check plays the Lambda platform itself: a Runtime API
server for each environment, the function URL's translation in each direction, and an event source's
reading of a result.

### Order of work

0. `platform server`: every specification's `port` lines move into it, with `pbt fmt` and
   `docs/language.md`. Nothing else changes, and every entry's acceptance tests must pass unchanged.
1. The Runtime API, environments, readiness and timeouts, with `--no-isolation`; `url` resources reached
   by request lines. `header-case` and `status-inferred` are found.
2. `event_source` through the SQS imitation, and the `new_environment` choice. The other four are found;
   as several services run only without isolation for now (ADR 0041), so does `referrals`.
3. Functions in a VM, with a Linux build of each program in the layer, once several services run in VMs.

## Consequences

- A team whose services are Lambda functions can specify and test them, with their own programs and
  images, and find the bugs that only Lambda's contract shows: state kept in memory, partial batch
  failures reported wrongly, work that outlives the timeout, and requests and responses that a function
  URL translates differently from a hand-written event.
- A specification of what a service does does not say how it is deployed. Moving a consumer from polling
  SQS to an event source, or an API from a server to a function URL, changes its `service` blocks, and no
  action.
- A function's environment is fresh only when the framework chooses, so a new environment costs a
  function's initialisation inside a test case, in real time. Shrinking removes the choice when it is not
  needed, but a run that draws many is slower.
- The platform runs on the host, as imitations do, so it needs no VM; with ADR 0041's services as host
  processes, a system of functions and services can be tested now.
- A layer holds a build for one operating system, so a specification of a compiled function names a
  Linux build for a VM and a host build without isolation. The open question on packaging grows by this,
  and by archives.
- ADR 0013 is amended: a `service` block names its platform, its `port` lines move into
  `platform server`, readiness is the platform's, and on `lambda` the framework sets the platform's
  variables. ADR 0012's and ADR 0013's examples keep the old form, as accepted records do; the corpus and
  `docs/language.md` change with step 0.
- Every specification is one block longer, and says how its service runs where a reader looks for it.
  `port` is no longer a word of the language but a resource of `server`, as `url` is of `lambda`.
- A port's name becomes the name of an entry point, as a function URL's is. The open question on naming
  values considers port names a mistake, to be replaced by named values; this record gives them a reason
  to stay, which that question now weighs.
- If accepted, the open question on services packaged as serverless functions is settled, for Lambda: the
  framework speaks the Runtime API, and a service exposes several entry points as resources of its
  platform or as several functions. Packaging from archives stays open, and joins the question on local
  images. The open question on event buses keeps asynchronous invocation, and loses the poller for SQS.
- A new open question: a public interface for platforms, decided when a third platform is wanted.
