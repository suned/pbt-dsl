# 0047. Imitate EventBridge, and route between imitations

- **Status:** Accepted
- **Date:** 2026-11-08
- **Deciders:** project owner
- **Related:** [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0040](0040-make-the-dsl-s-syntax-consistent.md),
  [0041](0041-run-several-services-together.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [open questions: event buses and delivery to functions](../open-questions.md#virtualization-layer),
  [the deployment description as the source of truth](../open-questions.md#virtualization-layer),
  [faults of imitated infrastructure](../open-questions.md#dsl)

## Context

[ADR 0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md) decides what an
imitation is, and SQS is the first. Its interface covers an EventBridge bus in part: a protocol layered on
HTTP (AWS JSON 1.1, `X-Amz-Target: AWSEvents.PutEvents`, from the same family as SQS's JSON 1.0), a resource
kind for a bus, an observation for an event the service puts, and choice points. If a bus only collected
the events a service put on it, adding one would need no record.

What a bus is for is routing. Rules match events against patterns and send each match to targets: an SQS
queue, a Lambda function invoked asynchronously, another bus. Services that talk through a bus never call
each other. One puts an event, a rule routes it, and another service gets it from a queue or as an
invocation. Three things this needs are decided nowhere:

1. **One imitation hands something to another.** A rule that targets an SQS queue puts a message in the
   SQS imitation. ADR 0037's imitations are separate values that the framework drives one at a time, and
   none can reach another. ADR 0025 ran into the same thing with SNS topics that fan out to queues, and
   so will a Lambda function's on-failure destination.
2. **The deployment's routing goes in the specification.** The open question on event buses asks whether
   rules are taken from the deployment description (Terraform) or stated in the specification, and how
   delivery order, duplication and delay become choices. ADR 0043 decided the poller between an SQS queue
   and a function, and left asynchronous invocation and its retries open.
3. **An event a service puts must reach another service in the specification.** ADR 0038 gives the
   specification a handle for a message it sends itself (`new m`), and the actions that deliver it draw
   that handle with `one of`. An event that a service puts has no handle, because an effect line binds
   nothing. Without one, no action can deliver it to the next service, and a chain of services is
   specified only as far as the first.

EventBridge's contract also leaves room that services rely on at their peril:

- **Delivery to each target is at least once.** An event may reach a target twice, and Lambda's
  asynchronous invocation may also invoke a function twice with an event it handled successfully.
- **There is no order.** Events reach a target in any order, and each target independently of the others.
- **Delivery may be late.** An event may wait in Lambda's queue for invocation, or reach a queue after
  events put later.
- **A failed asynchronous invocation is retried** after at least a minute, then after at least two, up to
  the function's maximum retry attempts and event age. After that the event goes to the function's
  on-failure destination, if it has one, and is otherwise dropped.
- **`PutEvents` takes at most ten entries**, and refuses a larger call as a whole. Each entry can fail on
  its own, and is then listed in `Entries` with an `ErrorCode`, with `FailedEntryCount` above 0.

### The corpus entry this is checked against

`loyalty` (proposed below) is the worked example: three Go services of a shop, built on the AWS SDK for
Go v2 and `aws-lambda-go`, that talk through one bus. `orders` dispatches an order's parcels, and publishes
each parcel dispatched. The carrier publishes each parcel it delivers, and a rule routes those events to
`orders`' inbox queue, transformed. When every parcel has arrived, `orders` publishes the order delivered,
and later perhaps refunded. A second rule invokes the Lambda function `loyalty` with those events for
orders of 100 or more, and `loyalty` awards or revokes points in `ledger`. The entry's six bugs all pass a
test in which each event is put once and arrives once, in order, at once.

## Options considered

1. **What imitates EventBridge.**
   - (a) **One AWS imitation** that plays SQS, EventBridge and later SNS together, so routing stays
     inside one value. A rule targeting a queue is then easy. But a user's imitation could never be a
     target, nor be targeted, and the AWS imitation would grow with every service AWS has.
   - (b) **An imitation of its own, `eventbridge`**, beside `sqs`, written against ADR 0037's public
     interface alone, as SQS is. Routing between them is then the interface's, as option 2 decides.
2. **How one imitation hands something to another.**
   - (a) An imitation holds the instance of the one it targets and calls it. The state of a test case is
     then no longer a set of separate values that can be copied and restored. Choices made inside the
     target would be drawn out of the framework's order, and a user's imitation would need access to
     another's internals.
   - (b) A common shape for "a message", which every imitation that can be a target accepts. It fixes
     what every target is, which a Kafka topic or an S3 bucket would not fit.
   - (c) **The imitation forwards, and the framework performs.** An imitation names the target in a
     setting that refers to a resource of another dependency, as an event source's `queue = sqs.events`
     already does (ADR 0043). When it routes something, it returns a **forward**: an operation of the
     target's imitation that does not involve the service, such as SQS's `send`, with the operation's
     fields and the handle of the thing forwarded. The framework performs it on the target as it performs
     a specification's operation. A target needs nothing new: anything that another producer can do to
     it, a bus can do too. The target's choices are drawn in the framework's order, so replay and
     shrinking work as before. A Lambda function as a target is forwarded to its platform's asynchronous
     invocation, in the same way.
3. **Where rules and targets come from.**
   - (a) From the project's Terraform, read when the specification is loaded. This is right where a
     project has it, and it is how a user thinks of the deployment. But it is the open question on
     the deployment description as the source of truth, which covers SQS queues and tables as much as
     rules, and it would tie this record to a deployment tool.
   - (b) None. The specification would say which service gets which event by delivering it. A service
     that puts an event the rules do not match would then still be tested as if it reached its
     consumer. A misnamed `detail-type` or an unexpected `source`, which is exactly what stops events in
     production, would go unseen.
   - (c) **Declared in the `dependency` block, as resources that mirror AWS's**: `bus`, `rule` and
     `target`, with the settings that `aws_cloudwatch_event_bus`, `aws_cloudwatch_event_rule` and
     `aws_cloudwatch_event_target` have. A user copies them from Terraform today. Reading them from
     Terraform later fills the same resources and changes no specification.
4. **How a pattern is written.**
   - (a) In the language's own patterns, `any x where …`. They look alike, but they mean something else.
     In EventBridge, a list in a pattern matches if any of its values does, a field the event lacks
     fails to match unless the pattern asks about `exists`, and arrays in an event match if any element
     does. Users would also translate every pattern by hand, and their translation would be what was
     tested.
   - (b) **AWS's event pattern, as a JSON value**, written as the object it is in Terraform's
     `jsonencode(…)` and meaning what it means to AWS. The imitation implements the whole documented
     language: exact values, `prefix`, `suffix`, `equals-ignore-case`, `wildcard`, `anything-but`
     (including its `prefix`, `suffix` and `wildcard` forms), `numeric`, `exists`, `cidr` and `$or`.
     `pbt check` rejects a pattern that AWS would reject. A setting's meaning is the imitation's, as an
     SQS queue's `visibility_timeout` is SQS's.
5. **How a rule names its targets.**
   - (a) A `targets` setting on the rule, a list. A target has settings of its own, such as an input
     transformer, an SQS message group and later a retry policy, so the list would hold nested blocks,
     which no other setting has.
   - (b) **A `target` resource of its own that names its rule**, as Terraform's
     `aws_cloudwatch_event_target` does, with exactly one of `queue = <dependency>.<queue>`,
     `function = <service>` or `bus = <bus>`. Resources stay flat, `<kind> <name> { … }`, as in every
     `dependency` and `platform` block.
6. **How the specification delivers an event to a function.**
   - (a) `do lambda invoke …`, which ADR 0043 rejected. It splits one thing, "pbt delivers the event", by
     which part of the framework does it.
   - (b) **`do eventbridge deliver e to eventbridge.<target>`**, an operation of the bus that delivers,
     as `do sqs deliver` is SQS's. It goes through the platform's asynchronous invocation, as
     `do sqs deliver` goes through an event source's poller. Its result field, `succeeded`, says whether
     the invocation succeeded. An event routed to a queue is delivered as any message is,
     `do sqs deliver e from sqs.<queue>`, whoever consumes it.
7. **The handle of something routed.**
   - (a) Each copy gets a new handle, one per target, as each is a new message to SQS. Nothing binds the
     new handles, so no action could draw them.
   - (b) **The handle stays with what the specification or the service created**, through every hop. An
     event `e` routed to a queue arrives there as a message whose handle is `e`. The resource in a
     delivery's line says which copy it is: `do sqs deliver e from sqs.inbox` and
     `do eventbridge deliver e to eventbridge.loyalty` are two deliveries of one event.
8. **A handle for an event the service puts.**
   - (a) None. The service's events could then be expected, but never delivered on.
   - (b) **`new <name>` in an effect line's head**, as in a `do` line's:
     `expect eventbridge put new e to eventbridge.shop with …` binds the handle of the event that the
     matching call created, for the rule's `afterwards` lines. `new` is how the language already names a
     thing a step creates (ADR 0040), and `any` remains for values. The same works for SQS,
     `expect sqs send new m to sqs.shipments …`, so a message one service sends can be delivered to
     another.
9. **What a bus holds.**
   - (a) Nothing, since EventBridge stores nothing. But then whether an event got onto the bus cannot be
     stated, and a call refused as a whole cannot be told apart from one accepted.
   - (b) **The events it accepted in this test case**, as an archive with no filter would hold them.
     `eventbridge.<bus>` reads them, as `sqs.<queue>` reads a queue, for a rule or an invariant to state
     that what the service answered matches what got onto the bus.

## Decision

1b, 2c, 3c, 4b, 5b, 6b, 7b, 8b and 9b, if accepted. The framework imitates Amazon EventBridge as
`imitate eventbridge`, an imitation written against ADR 0037's public interface alone. It routes events to
SQS queues through the SQS imitation and to Lambda functions through their platform. Each delivery, its
order, its duplicates, its delay and its retries is a choice of the test case.

### Changes to the imitation interface (amending ADR 0037)

- **A setting may refer to a resource of another dependency**, with the imitation and the kind it must
  be, such as a queue of an `sqs` dependency, or to a service on a given platform, such as a `lambda`
  function. `pbt check` resolves and checks every reference.
- **An imitation may forward.** At the end of a step, the framework asks each imitation what it routes,
  and the imitation answers with forwards. A forward names a resource it refers to, one of that
  resource's operations that does not involve the service, the operation's fields, and the handle
  forwarded. The framework performs the forwards in order, each on its target, and the target's
  observations and choices are its own. A forward to a function goes to the platform's asynchronous
  invocation, which is internal to the framework, as ADR 0043's platforms are.
- **Handles are the framework's.** They are numbered once per test case across all imitations, so a
  forward carries a handle unchanged. An imitation that creates a thing is given its handle, and one that
  receives a forward keeps the one it was given. A report names a handle by the word of the imitation
  that created it, such as `event#3` or `message#0`.
- **An observation's head may bind**, as an operation's head already can (`Part::Binds`), and the thing
  the call created gets the handle that the effect line names.

### The language (amending ADR 0038 and ADR 0043)

- **`new <name>` in an effect line**, in the slot that an imitation's observation declares, binds the
  handle of what the matching call created, for that rule's `afterwards` lines. A line inside a `for each`
  block cannot bind, as before. A call that the infrastructure refused still matches the line, as every
  effect line matches calls, and its handle is then never routed or delivered.
- **A target resource may refer to a service by its name**, `function = loyalty`.
- **A Lambda function needs a `url`, an `event_source`, or a `target` that names it.** ADR 0043 required
  one of the first two.
- **`lambda` takes three more settings**, for asynchronous invocation, as Lambda's event invoke
  configuration has them: `maximum_retry_attempts` (0 to 2, `2`), `maximum_event_age` (`1m` to `6h`,
  `6h`) and `on_failure`, a queue of an imitated SQS dependency (none by default).

### `loyalty` in the proposed syntax

```text
// A shop's orders and its loyalty programme, which talk through an EventBridge bus (SPEC.md). orders
// dispatches parcels and publishes what happens to an order; the carrier publishes each parcel it
// delivers, which a rule routes to orders' inbox queue; another rule invokes loyalty with every large
// order delivered or refunded, and loyalty records points in ledger.
service orders {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./orders", "--port", "{api}"]
  env AWS_ENDPOINT_URL_EVENTBRIDGE = "http://{eventbridge}"
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  env EVENT_BUS_NAME = "shop"
  env INBOX_QUEUE_URL = "http://{sqs}/000000000000/orders-inbox"

  platform server {
    port api = 8080
  }
}

service loyalty {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/var/task"
  workdir = "/var/task"
  command = ["./loyalty"]
  env LEDGER_URL = "http://{ledger.api}"

  platform lambda {
    timeout = 2s
    maximum_retry_attempts = 2
    maximum_event_age = 6h
    on_failure = sqs.loyalty_failed
  }
}

service ledger {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./ledger", "--port", "{api}"]

  platform server {
    port api = 8081
  }
}

// The shop's bus, as its Terraform declares it: the carrier's deliveries go to orders' inbox, and orders'
// outcomes for large orders invoke loyalty.
dependency eventbridge {
  imitate eventbridge at "events.test:80"
  bus shop

  rule parcels {
    bus = shop
    pattern = {"source": [{"prefix": "carrier."}], "detail-type": ["ParcelDelivered"]}
  }

  target inbox {
    rule = parcels
    queue = sqs.inbox
    input_paths = {"order": "$.detail.order", "parcel": "$.detail.parcel"}
    input_template = """{"order": <order>, "parcel": <parcel>}"""
  }

  rule outcomes {
    bus = shop
    pattern = {
      "source": ["shop.orders"],
      "detail-type": ["OrderDelivered", "OrderRefunded"],
      "detail": {"total": [{"numeric": [">=", 100]}]},
    }
  }

  target loyalty {
    rule = outcomes
    function = loyalty
  }
}

dependency sqs {
  imitate sqs at "sqs.test:80"

  queue inbox {
    name = "orders-inbox"
  }

  queue loyalty_failed
}

// Every order; each parcel that arrived, as "<order>/<parcel>"; the customers enrolled in the programme,
// their balances, and the award recorded for each order; the orders whose points were revoked. The events
// that reach a service: the order and parcel of each delivery the carrier published, the order of each
// order delivered or refunded, and when orders published each order delivered.
state orders = empty map
state arrived = empty set
state enrolled = empty set
state balances = empty map
state awards = empty map
state revoked = empty set
state parcel_order = empty map
state parcel_of = empty map
state delivered_order = empty map
state refunded_order = empty map
state published_at = empty map

random order_ids = earlier order_ids or text matching /[a-z0-9]{1,8}/
random customers = text matching /[ab]/
random totals = integer between 1 and 1000
random parcel_ids = text matching /p1?[0-9]/
random parcel_lists = list of parcel_ids unique with length between 1 and 20
random delays = duration between 1s and 3m

// Every parcel of an order that orders took is on the bus: it answers 201 only once they are.
invariant parcels_published {
  all(
    all(
      {"source": "shop.orders", "detail-type": "ParcelDispatched", "detail": {"order": o, "parcel": p}}
        in eventbridge.shop
      for each p in orders[o]["parcels"]
    )
    for each o in orders
  )
}

action timestep(delay from delays) {
  do clock advance delay
}

action place(id from order_ids, customer from customers, total from totals, parcels from parcel_lists) {
  do http PUT "/orders/{id}" to orders.api with body {"customer": customer, "total": total, "parcels": parcels}
  when id in orders -> expect response with status 409, body {"error": "exists"}
  otherwise         -> {
    expect response with status 201, body {"id": id, "status": "dispatched"}
    for each p in parcels {
      expect eventbridge put to eventbridge.shop with
        source "shop.orders",
        detail_type "ParcelDispatched",
        detail {"order": id, "parcel": p}
    }
    afterwards orders[id] becomes {"customer": customer, "total": total, "parcels": parcels, "status": "dispatched"}
  }
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" to orders.api
  when id in orders -> expect response with status 200, body {"id": id, "status": orders[id]["status"]}
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

action refund(o from one of orders) {
  do http POST "/orders/{o}/refund" to orders.api
  when orders[o]["status"] != "delivered" -> expect response with status 409, body {"error": "not_delivered"}
  otherwise                               -> {
    expect response with status 200, body {"id": o, "status": "refunded"}
    expect eventbridge put new r to eventbridge.shop with
      source "shop.orders",
      detail_type "OrderRefunded",
      detail {"order": o, "customer": orders[o]["customer"], "total": orders[o]["total"]}
    afterwards orders[o]["status"] becomes "refunded"
    afterwards refunded_order[r] becomes o
  }
}

// The carrier publishes each parcel it delivers; the rule `parcels` routes it to orders' inbox.
action carrier_delivers(o from one of orders, p from parcel_ids) {
  do eventbridge put new e to eventbridge.shop with
    source "carrier.parcels",
    detail_type "ParcelDelivered",
    detail {"order": o, "parcel": p}
  afterwards parcel_order[e] becomes o
  afterwards parcel_of[e] becomes p
}

// orders receives each delivery from its inbox: at least once, in any order. Once every parcel of an order
// has arrived, it publishes the order delivered, and deletes the message once that is on the bus.
action parcel_arrives(e from one of parcel_order) {
  do sqs deliver e from sqs.inbox
  when parcel_of[e] not in orders[parcel_order[e]]["parcels"]       -> expect response with deleted true
  when orders[parcel_order[e]]["status"] != "dispatched"            -> expect response with deleted true
  when "{parcel_order[e]}/{parcel_of[e]}" in arrived                -> expect response with deleted true
  when all(
    "{parcel_order[e]}/{q}" in arrived or q = parcel_of[e] for each q in orders[parcel_order[e]]["parcels"]
  )                                                                 -> {
    expect response with deleted {
      "source": "shop.orders",
      "detail-type": "OrderDelivered",
      "detail": {
        "order": parcel_order[e],
        "customer": orders[parcel_order[e]]["customer"],
        "total": orders[parcel_order[e]]["total"],
      },
    } in eventbridge.shop
    expect eventbridge put new d to eventbridge.shop with
      source "shop.orders",
      detail_type "OrderDelivered",
      detail {
        "order": parcel_order[e],
        "customer": orders[parcel_order[e]]["customer"],
        "total": orders[parcel_order[e]]["total"],
      }
    afterwards "{parcel_order[e]}/{parcel_of[e]}" in arrived
    afterwards orders[parcel_order[e]]["status"] becomes "delivered"
    afterwards delivered_order[d] becomes parcel_order[e]
    afterwards published_at[d] becomes now
  }
  otherwise                                                         -> {
    expect response with deleted true
    afterwards "{parcel_order[e]}/{parcel_of[e]}" in arrived
  }
}

action enroll(customer from customers) {
  do http PUT "/customers/{customer}" to ledger.api
  when customer in enrolled -> {
    expect response with status 200, body {"customer": customer, "balance": balances[customer]}
  }
  otherwise                 -> {
    expect response with status 200, body {"customer": customer, "balance": 0}
    afterwards customer in enrolled
    afterwards balances[customer] becomes 0
  }
}

action get_customer(customer from customers) {
  do http GET "/customers/{customer}" to ledger.api
  when customer in enrolled -> {
    expect response with status 200, body {"customer": customer, "balance": balances[customer]}
  }
  otherwise                 -> expect response with status 404, body {"error": "not_found"}
}

action get_award(o from one of orders) {
  do http GET "/entries/award-{o}" to ledger.api
  when o in awards -> expect response with status 200, body awards[o]
  otherwise        -> expect response with status 404, body {"error": "not_found"}
}

// The bus invokes loyalty with each large order delivered: at least once, in any order with refunds, and
// again after an invocation that failed. An award expires a year after the order was delivered.
action award(e from one of delivered_order) {
  do eventbridge deliver e to eventbridge.loyalty
  when delivered_order[e] in awards or delivered_order[e] in revoked     -> {
    expect response with succeeded true
  }
  when orders[delivered_order[e]]["customer"] not in enrolled           -> {
    expect response with succeeded false
  }
  otherwise                                                             -> {
    expect response with succeeded true
    afterwards balances[orders[delivered_order[e]]["customer"]] becomes
      balances[orders[delivered_order[e]]["customer"]] + orders[delivered_order[e]]["total"]
    afterwards awards[delivered_order[e]] becomes {
      "id": "award-{delivered_order[e]}",
      "customer": orders[delivered_order[e]]["customer"],
      "points": orders[delivered_order[e]]["total"],
      "expires_at": unix_seconds(published_at[e] + 8760h),
    }
  }
}

// A refund revokes the order's award, and one that arrives first keeps the award from being made.
action revoke(e from one of refunded_order) {
  do eventbridge deliver e to eventbridge.loyalty
  when refunded_order[e] in revoked                                     -> expect response with succeeded true
  when orders[refunded_order[e]]["customer"] not in enrolled            -> expect response with succeeded false
  when refunded_order[e] in awards                                      -> {
    expect response with succeeded true
    afterwards balances[orders[refunded_order[e]]["customer"]] becomes
      balances[orders[refunded_order[e]]["customer"]] - orders[refunded_order[e]]["total"]
    afterwards refunded_order[e] in revoked
  }
  otherwise                                                             -> {
    expect response with succeeded true
    afterwards refunded_order[e] in revoked
  }
}
```

The example uses only one new line: `do eventbridge deliver … to …`. `do eventbridge put`, the effect line
`expect eventbridge put` and `eventbridge.shop` have the same shape as SQS's lines. `new` in an effect line
is ADR 0040's `new` in a further place. The dependency blocks are ADR 0038's, with resources that refer to
each other. How the framework finds each bug:

| Bug | In | What the framework draws | What fails |
|---|---|---|---|
| `parcels-over-ten` | orders | `place` with eleven or more parcels | `parcels_published`: the service put every parcel in one `PutEvents`, which was refused as a whole, and answered `201` |
| `count-not-set` | orders | an order with two parcels; the first one's delivery put once, and delivered twice (the bus's duplicate, or SQS's redelivery) | an `OrderDelivered` put that no line expects, `effect`: the service counted deliveries, not parcels |
| `award-per-delivery` | loyalty | an enrolled customer's order delivered; its event delivered to `loyalty` twice; `get_customer` | the balance: each invocation recorded an award under an id of its own |
| `refund-before-award` | loyalty | an order delivered and refunded, the refund's event delivered first; `get_customer` | the balance: a revocation with nothing to revoke was dropped, and the award made after it |
| `error-swallowed` | loyalty | an order of a customer not enrolled, its event delivered | `succeeded`: the function returned success when `ledger` refused, so Lambda never retries |
| `expiry-from-now` | loyalty | an order delivered, `timestep`, its event delivered; `get_award` | `expires_at`: a year from the invocation, not from the event's `time` |

`parcels-over-ten` needs a limit that the imitation enforces. `count-not-set` and `award-per-delivery` need
the bus's duplicates. `refund-before-award` needs deliveries out of order, `error-swallowed` needs
asynchronous invocation and its retries, and `expiry-from-now` needs delivery after a delay on the
service's clock. All six need an event that a service put to be delivered to another service, through a
rule. The two `put`s from `orders` that `loyalty` handles are bound with `new` in an effect line, and
`parcel_arrives` is a delivery through a queue that a rule filled.

### Rules

- **`bus <name>`**: an event bus, with `name` (the resource's by default). There is no implicit `default`
  bus, so a service that puts on it declares `bus default`.
- **`rule <name> { bus = <bus>, pattern = <object> }`**: `pattern` is an EventBridge event pattern, as
  JSON. `pbt check` rejects one that AWS would reject, and an operator the imitation does not implement.
- **`target <name> { rule = <rule>, … }`** with exactly one of:
  - `queue = <dependency>.<queue>`, a queue of an imitated SQS dependency, with `group` (a FIFO queue's
    message group, required for one), the message's deduplication id being the event's id, as AWS's is;
  - `function = <service>`, a service on `lambda`, invoked asynchronously through its platform.
  It may also take `input` (a fixed JSON value), `input_path` (a JSONPath) or
  `input_paths` with `input_template`, as AWS's input transformer. A target with none gets the event's
  envelope.
- **`do eventbridge put new <event> to <dependency>.<bus> with source <text>, detail_type <text>,
  detail <object>[, resources <list>]`**: another service puts an event. It is routed at the end of the
  step.
- **`expect eventbridge put [new <event>] to <dependency>.<bus> [with source …, detail_type …,
  detail …, resources …]`**: an entry of a `PutEvents` call by the service. Each entry is a call, as each
  entry of `SendMessageBatch` is.
- **`do eventbridge deliver <event> to <dependency>.<target>`**: for a target that names a function, the
  platform invokes the function with the event. It is chosen only when the event is waiting for that
  target and any retry delay has passed on the service's clock. Its result field is `succeeded`:
  whether the invocation returned without a function error or a timeout. A delivery for a target that
  names a queue is SQS's `do sqs deliver … from …`.
- **`eventbridge.<bus>`**: the events the bus accepted in this test case, oldest first, each as
  `{"source": …, "detail-type": …, "detail": …}`. The field names in a `put` line follow the language's
  names (`detail_type`), and the state follows the envelope's (`detail-type`).
- **An event** is a handle, shown as `event#n`. Routed to a queue, the message keeps the event's handle.
  Two copies of one event in one queue, from two rules or a duplicate, are two deliveries of the same
  handle, as a redelivered message is.

### EventBridge's declaration

| | |
|---|---|
| Protocol | AWS JSON 1.1 on HTTP: `PutEvents`, with any credentials; found by the SDKs through `AWS_ENDPOINT_URL_EVENTBRIDGE` |
| Settings | `account` (`"000000000000"`), `region` (`"eu-west-1"`) |
| Resources | `bus`, `rule`, `target` (above) |
| Operations | `put new <event>` (does not involve the service); `deliver <event>` (delivers, to a function target), result `succeeded` |
| Observation | `put [new <event>]`, with `source`, `detail_type`, `detail`, `resources` |
| State of a bus | the events accepted |
| Limits enforced | at most ten entries in a call, refused as a whole beyond that; 256 KiB a call; `Source`, `DetailType` and `Detail` required, and `Detail` a JSON object, otherwise the entry fails with AWS's error code |
| Envelope | `version` `"0"`, `id` (made from the handle, so a replay gives the same), `detail-type`, `source`, `account`, `time` (the service's clock when it was put), `region`, `resources`, `detail` |

Its choices, each 0 when well behaved:

| Choice point | Values, from well behaved |
|---|---|
| `duplicate` | an event routed to a target once, or once more |
| `routing_order` | the events routed at the end of one step reach each target in the order they were put, or in another |
| `routing_delay` | an event reaches a queue at the end of its step, or at the end of a later one |
| `redelivery` (Lambda's asynchronous invocation) | a function target's event is delivered again after it succeeded, or not |

Asynchronous invocation is the platform's (ADR 0043), as its poller is. It holds each event for a
function, invokes the function when `do eventbridge deliver` is drawn, and after a failure makes the event
ready again after one minute, and then two, on the service's clock. Once `maximum_retry_attempts` retries
have failed, or the event is older than `maximum_event_age`, it forwards an invocation record to
`on_failure`, with the event as its `requestPayload`, as Lambda does. When to deliver an event that is
ready is the framework's choice, as for any delivery, so late and out-of-order invocation need no choice
point of their own. The platform's `new_environment` choice applies to each invocation, as it does for
an event source.

`PutEvents` faults, such as a call answered `5xx` or an entry failed with `InternalFailure` or
`ThrottlingException`, are declared as choice points and drawn once the record on faults of imitated
infrastructure decides how, as SQS's are.

### Out of scope

- **Scheduled rules** (`schedule_expression`) and EventBridge Scheduler. Their events are made by the
  infrastructure on the clock, with no handle that the specification bound. This is a new open question.
- **Targets other than SQS queues and Lambda functions**: another bus, SNS (not imitated yet), Step
  Functions, API destinations, Kinesis.
- **A target's own retry policy and dead-letter queue**, which take effect only when delivery to the
  target fails, and so wait for faults.
- Archives and replay, cross-account buses, schema registries, EventBridge Pipes, and the management API
  (`PutRule`, `ListRules`, …). A service that calls these at startup gets ADR 0037's `imitation` finding.
- **Reading rules from Terraform**, which stays with the open question on the deployment description as
  the source of truth.

### The corpus entry: `loyalty`

| Service | Kind | Language |
|---|---|---|
| `orders` | HTTP service; puts events on the `shop` bus, and polls its inbox queue | Go, AWS SDK for Go v2 |
| `loyalty` | Lambda function, the target of the `outcomes` rule, invoked asynchronously | Go, `aws-lambda-go` |
| `ledger` | HTTP service holding each enrolled customer's balance and entries, idempotent by entry id, refusing an entry for a customer not enrolled with `409 not_enrolled` | Go |

Like `referrals`, every service accepts every variant, and a planted bug is a branch in the service it
belongs to. Its self-check stands in for EventBridge and SQS with a local server that speaks both JSON
protocols. It uses time and runs a Lambda function, so its bugs are caught in a VM. It exercises what no
other entry does: rules that route by pattern (`prefix`, `numeric`), an input transformer, a queue that a
bus fills, asynchronous invocation with retries and an on-failure destination, and a chain of three
services in which every event that a service puts is handed on to the next.

## Consequences

- EventBridge is the second imitation, and the first that is a client of another. Routing goes through
  the public interface, so a user's imitation can be a target or route to one, and SNS's fan-out to
  queues (ADR 0025) becomes a forward.
- Handles move from each imitation to the framework. Reports and the SQS imitation change with them,
  but no specification does.
- `new` in an effect line lets a specification follow a message or event from the service that sent it
  to the one that consumes it. Specifications of several services joined by infrastructure (ADR 0041)
  can then state the whole chain, and `fulfilment`'s shipments could be delivered on.
- Rules are copied from Terraform into the specification by hand until the question on the deployment
  description as the source of truth is decided. A copy that drifts from the deployment tests the copy.
- Specifications that route on patterns must model the routing themselves: an event that a rule routes
  and no action draws is a mistake in the specification. `pbt check` cannot evaluate a pattern against
  a model, so this is found when the event is first routed.
- Without a way to name a value, `parcel_arrives` repeats `orders[parcel_order[e]]`. This is the open
  question on naming values again.
- If accepted, the open question on event buses and delivery to functions is settled for EventBridge
  and Lambda's asynchronous invocation. New open questions: scheduled rules and EventBridge Scheduler,
  and targets' retry policies and dead-letter queues together with faults.
