# The specification language

This is the reference for `.pbt` specifications as they are today. The reasons behind each choice are in the
ADRs: [0011](adr/0011-form-of-the-dsl-and-its-model-language.md) (why a language of its own),
[0012](adr/0012-syntax-of-the-dsl-version-1.md) (version 1), [0013](adr/0013-run-configuration.md) (the
`service` block), [0015](adr/0015-syntax-of-the-dsl-version-2.md) (version 2),
[0019](adr/0019-check-invariants-after-every-action.md) (invariants),
[0020](adr/0020-time-in-the-dsl.md) (time), [0021](adr/0021-effects-in-the-dsl.md) (effects),
[0028](adr/0028-generate-structured-and-invalid-input.md) (structured and invalid input),
[0030](adr/0030-resources-in-the-dsl.md) (resources),
[0032](adr/0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md) (protocols),
[0033](adr/0033-graphql-in-the-dsl.md) (GraphQL), [0034](adr/0034-graphql-subscriptions-in-the-dsl.md)
(subscriptions), [0037](adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md) and
[0038](adr/0038-imitated-infrastructure-in-the-dsl.md) (imitated infrastructure) and
[0039](adr/0039-mark-an-action-s-stimulus-with-do.md) (`do`),
[0040](adr/0040-make-the-dsl-s-syntax-consistent.md) (consistent syntax),
[0041](adr/0041-run-several-services-together.md) (several services),
[0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md) (infrastructure run from an
image) and [0054](adr/0054-name-expressions-with-let.md) (names). The examples come from the corpus:
[`kv-store.pbt`](../corpus/kv-store/kv-store.pbt), [`accounts.pbt`](../corpus/accounts/accounts.pbt),
[`sessions.pbt`](../corpus/sessions/sessions.pbt), [`attachments.pbt`](../corpus/attachments/attachments.pbt),
[`orders.pbt`](../corpus/orders/orders.pbt), [`canvases.pbt`](../corpus/canvases/canvases.pbt),
[`projects.pbt`](../corpus/projects/projects.pbt), [`rooms.pbt`](../corpus/rooms/rooms.pbt),
[`fulfilment.pbt`](../corpus/fulfilment/fulfilment.pbt), [`shop.pbt`](../corpus/shop/shop.pbt) and
[`notes.pbt`](../corpus/notes/notes.pbt).

A specification says what a service must do, as a reviewer would want to read it. Every line is a
statement about the service. `=` gives a name or a setting its value, `==` compares, and nothing is
assigned after it is given: a name keeps its value, and the state changes only as `afterwards` lines say
([ADR 0054](adr/0054-name-expressions-with-let.md)).

## Structure

A file has one or more `service` blocks (see [Several services](#several-services)), at most one
`protocol` block for each protocol (see
[Protocols](#protocols)), any number of `dependency` blocks (see
[Imitated infrastructure](#imitated-infrastructure) and
[Infrastructure run from an image](#infrastructure-run-from-an-image)), and any number of `state`, `random`, `let`, `action` and
`invariant` declarations, in any order. An `expect` line stands only in an action. Comments start with
`//` and stand on a line of their own.

```text
service accounts { … }

state balances = empty map
state issued = empty set

random ids = one of issued or integer between 1 and 1000

action open() { … }
invariant no_negative_balance { … }
```

`pbt check` reports mistakes with their place in the file before anything runs. `pbt fmt` writes the one
canonical layout.

## The service

```text
service kv_store {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  ready_timeout = 10s

  platform server {
    port api = 8080
  }
}
```

| Entry | Meaning | Default |
|---|---|---|
| `image = "<ref>"` | the OCI image, by digest or by tag; a tag is resolved to a digest once per run | required |
| `layer "<dir>" at "<path>"` | a directory, relative to the specification, added to the image; repeatable | none |
| `workdir = "<path>"` | the working directory | the image's |
| `command = ["…", …]` | the full command, replacing the image's | the image's |
| `env NAME = "…"` | an environment variable; repeatable | the image's |
| `ready_timeout = <duration>` | how long to wait for the service to be ready (`500ms`, `10s`, `2m`, `1h`) | `30s` |
| `memory_limit = <size>` | a hard limit on the service's memory, as a container's (see [Resources](#resources)) | the VM's memory |
| `platform <name> { … }` | how the service runs and is reached (below) | required |

Every `service` block has exactly one `platform` block
([ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)). The rest of the block is what
runs; the platform says how it runs and where it is reached. Its lines are the platform's settings,
`<setting> = <value>`, and its resources, written `<kind> <name> = <value>` when one value defines them, as
a port is, and otherwise as a dependency's are (see [Imitated infrastructure](#imitated-infrastructure)).
`pbt check` reports a setting or a kind of resource the platform does not have. Two platforms are built
in:

- **`server`**: the service is a server that listens on ports. It has no settings, and one kind of
  resource, `port <name> = <number>`, the number the service listens on; one port for now, and at least one
  for a service that actions send requests to. The service is ready once every port accepts a connection.

- **`lambda`**: the service is an AWS Lambda function. Its program does not listen: it asks the Lambda
  Runtime API for work, as every Lambda runtime does, and the framework serves that API to it. `command`
  starts the program, as the platform would, and `env` adds to the variables Lambda sets, which it may not
  set itself (`AWS_LAMBDA_RUNTIME_API`, `AWS_REGION`, `_HANDLER`, `TZ` and the others Lambda sets).

  ```text
  service api {
    …
    command = ["./api"]
    env STORE_URL = "http://{store.api}"

    platform lambda {
      timeout = 2s
      url public
    }
  }

  service events {
    …
    command = ["./events"]

    platform lambda {
      event_source events {
        queue = sqs.events
        batch_size = 10
        report_batch_item_failures = true
      }
    }
  }
  ```

  | Line | Meaning | Default |
  |---|---|---|
  | `timeout = <duration>` | how long an invocation may take, at most `15m`; one that takes longer is stopped and fails | `3s` |
  | `handler = "<text>"` | `_HANDLER`, which AWS's runtime interface clients read | none |
  | `region = "<text>"` | `AWS_REGION` | `"eu-west-1"` |
  | `url <name>` | a function URL, at most one; requests reach it as `to api.public`, and other services as `"{api.public}"` | none |
  | `event_source <name> { … }` | an SQS event source: `queue`, a queue of an imitated dependency, as `sqs.events` (required); `batch_size`, the most messages in one invocation, 1 to 10 (`10`); `report_batch_item_failures`, whether the function reports the messages it could not apply (`false`) | none |
  | `maximum_retry_attempts = <n>` | how many times a failed asynchronous invocation is retried, 0 to 2 | `2` |
  | `maximum_event_age = <duration>` | how long an event may wait for an asynchronous invocation, `1m` to `6h` | `6h` |
  | `on_failure = <dependency>.<queue>` | an SQS queue an event that failed for good is sent to, as an invocation record | none |

  A function has one execution environment, which handles one invocation at a time. It is ready once its
  program first asks for an invocation; one that reports an initialisation error or exits first stops the
  run with its output. An invocation that outlives the `timeout`, measured on the host, or whose program
  exits, fails, and the next invocation starts a new environment, which runs the program's initialisation
  again. A function URL turns each request into an event in payload format 2.0, with header names in lower
  case, and answers with the `statusCode`, `headers`, `cookies` and `body` of the function's response; a
  response that is JSON without a `statusCode` is answered `200` with the JSON as its body, and a function
  error `502`.

  An event source's poller receives from its queue as Lambda's does, and invokes the function with each
  batch, as `{"Records": [...]}`. `do sqs deliver m from sqs.events` delivers through it: what is
  delivered, and how many messages come together, are SQS's choices, and the action's `deleted` says what
  the poller deleted. After a function error or a timeout it deletes nothing; otherwise it deletes every
  message, unless `report_batch_item_failures` is set and the response lists `batchItemFailures`, when it
  deletes those not listed, and none if one is named by anything but the message id of one of the batch's
  messages. The step ends once the poller waits for messages again, even with messages still in flight.
  Before a request to its URL or a delivery through an event source, the platform may give the function a
  new execution environment, as Lambda may before any invocation; it is a choice, 0 being none, and a
  report shows it on the step's line as `(new environment)`. An invocation stopped at its timeout during a
  step is told with what was observed, as ``(`events` was stopped at its timeout of 2s)``.

  A function that an EventBridge target names is invoked asynchronously (see [EventBridge](#eventbridge)):
  the platform holds each event the target sends it, and `do eventbridge deliver e to eventbridge.<target>`
  invokes the function with one. An invocation that fails is retried a minute later, and the next two
  minutes after that, on the service's clock, up to `maximum_retry_attempts`; an event that has failed for
  good, or waited longer than `maximum_event_age`, goes to `on_failure` as Lambda's invocation record, with
  the event as its `requestPayload`. Which ready event comes next, and whether one already handled comes
  again, as Lambda may invoke a function twice with one event, are choices.

  A function needs a `url`, an `event_source`, or a target that names it. In a VM, the guest agent serves the program the Runtime
  API inside the VM, which is saved once the program first asks for an invocation, so that every test case
  starts from the initialised environment; a new environment is the program started again in its VM,
  with `/tmp` emptied, which is not an effect. Another service reaches a function URL at the function's
  name, on port 80 (`"{api.public}"` is `api:80`). A compiled function runs a Linux build in a VM and a
  host build with `pbt run --no-isolation`, which runs it as a host process
  ([ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [ADR 0044](adr/0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md)).

Strings in `command` and `env` may name a port of the service's own platform, as in `"{api}"`, which stands for its number (inside the
`service` block a port is named alone; elsewhere it is named with its service, `kv_store.api`), or a
dependency, as in `"http://{sqs}"`, which stands for where the service reaches it (see
[Imitated infrastructure](#imitated-infrastructure)). With
`pbt run --no-isolation`, the command runs on the host; a `workdir` inside a layer's path is that layer's
directory there.

### Several services

A specification may declare several services, which run together: a system of a team's own services
that call each other ([ADR 0041](adr/0041-run-several-services-together.md)). Each has its own `service`
block, with its own image, command and ports, and the model describes the system they make up. The
examples are from [`shop.pbt`](../corpus/shop/shop.pbt).

```text
service checkout {
  …
  command = ["node", "server.js", "--port", "{api}", "--inventory", "http://{inventory.api}", "--payments", "http://{payments.api}"]

  platform server {
    port api = 8080
  }
}

service inventory {
  …

  platform server {
    port api = 8080
  }
}

action place(account from accounts, sku from skus, quantity from quantities) {
  do http POST "/orders" to checkout.api with
    body {"account": account, "sku": sku, "quantity": quantity}
  …
}

action get_stock(sku from skus) {
  do http GET "/stock/{sku}" to inventory.api
  …
}
```

- **Names.** Every service has a name of its own, and no dependency has the same name. A port's name
  belongs to its service: two services may each have an `api`.
- **`{<service>.<port>}`** in `command` and `env` stands for the address at which that port of that service
  is reached, `<host>:<port>`, as `{<dependency>}` does for a dependency. In a VM it is the service's
  name, with each `_` written `-`, and the declared number (`inventory:8080`); without isolation it is
  `127.0.0.1` and the port the service listens on. `{api}` alone, in a service's own block, is still the
  number it listens on.
- **Every action** acts on any service: its `do` line names the service and port, as every request line
  does.
- **Traffic between the services is not an effect.** The specification describes the system from outside:
  no line states the calls one service makes to another, and none is needed. A rule that a call from
  `checkout` to `inventory` makes still has no effect line for it.
- **Running them.** Each service runs in a VM of its own, from its own image. They are started together,
  in no order they may rely on, and each is saved once its ports accept connections; every test case
  restores them all. The framework is the network between them: a connection from one service to
  another's address leaves the first VM and is passed by the host into the second. While they start,
  services cannot reach one another or the imitated dependencies, which a test case's restore connects;
  they can reach the dependencies run from an image, which start first (see
  [Infrastructure run from an image](#infrastructure-run-from-an-image)). Every
  service has the one clock. A step ends once no request between services waits for its answer and
  their traffic has been quiet for a moment.
- **Without isolation**, `pbt run --no-isolation --free-ports` starts each service as a host process on
  a port of its own, one after another, and a test case's services are all ready before it starts.
  Without `--free-ports`, two services that listen on the same number are refused.

## State

```text
state store = empty map
state issued = empty set
```

The model's state at the start of every test case. A map holds values by key; a set holds elements.
Their types follow from how they are used.

## Random values

`random <name> = <alternative> or <alternative> …` defines values that action arguments are drawn from.
The first alternative is the simplest, and shrinking moves towards it.

| Alternative | Draws |
|---|---|
| `text` | any text of up to 32 characters, shrinking towards the empty string |
| `text with length between <a> and <b>` | text of `a` to `b` characters (code points), often at or next to either end |
| `text matching /<regex>/` | text that matches the regular expression, shrinking towards the shortest match |
| `"pickup"`, `12`, `true`, `null` | that value; `"pickup" or "standard" or "express"` is a fixed set of values |
| `<random>` | a value of another `random` definition |
| `{"<field>": <alternatives>, …}` | an object with those fields, each drawn from its alternatives |
| `absent` | as a field's value only: the field is left out, as in `"note": absent or text` |
| `{...<random>, …}` | an object with the fields of a definition that draws one object, and the fields after it, which replace those of the same name |
| `list of <alternative> with length between <a> and <b>` | a list of `a` to `b` elements, often at or next to either end |
| `list of <alternative> unique with length …` | a list in which no two elements are equal |
| `list of <alternative> unique by "<field>" with length …` | a list in which no two elements have the same value in that field |
| `invalid <random>` | a value one change away from a value of the definition, and not one of its values (see [Invalid input](#invalid-input)) |
| `integer between <a> and <b>` | an integer from `a` to `b`, both included, often a boundary value (the ends, the values next to them, and the value closest to 0); shrinking towards the value closest to 0 |
| `duration between <a> and <b>` | a duration from `a` to `b`, such as `duration between 1s and 24h`, in whole steps of the smallest unit in `a` and `b` (here seconds); boundary values and shrinking as for integers |
| `earlier <random>` | a value drawn from that definition earlier in the same test case |
| `one of <state>` | an element of a set, or a key of a map, from the model's state; the one that entered it first is the simplest ([ADR 0023](adr/0023-draw-one-of-in-the-order-values-entered-the-state.md)) |

```text
random keys = earlier keys or text matching /[A-Za-z0-9_-]{1,64}/
random amounts = earlier amounts or integer between 1 and 2000
random ids = one of issued or integer between 1 and 1000
```

An object's or a list's alternatives are written in place, so `or` inside an object belongs to one field,
up to the next `,`:

```text
random items = {
  "sku": skus,
  "quantity": integer between 1 and 99,
  "unit_price": integer between 0 and 100000,
}

// An address is required for delivery, and not allowed for pickup.
random orders = {...basics, "shipping": "pickup"}
  or {...basics, "shipping": "standard" or "express", "address": addresses}
```

A regular expression covers the whole text. It has literals, escapes (`\d`, `\w`, `\s`, `\n`, `\r`, `\t`
and escaped punctuation), classes with ranges and negated classes (`[^@ ]`), `.`, `*`, `+`, `?`, `{m}`,
`{m,}`, `{m,n}`, groups and `|`. `.` and a negated class draw from the characters `text` draws.

A definition may not refer to itself, through any of the forms above; `earlier` may.

`earlier` and `one of` have nothing to draw at first. While they cannot, the other alternatives are used.
An action with an argument that cannot be drawn yet is not chosen, so `random existing = one of balances`
makes an action that only ever acts on accounts that exist. A definition that can never draw anything is
an error.

## Actions

An action is one step, told in full: the one thing pbt does, on its `do` line, what must follow from it,
and how the state changes.

```text
action withdraw(id from ids, amount from amounts) {
  do http POST "/accounts/{id}/withdraw" to accounts.api with body {"amount": amount}
  when id not in balances    -> expect response with status 404, body {"error": "not_found"}
  when amount > balances[id] -> {
    expect response with status 409, body {"error": "insufficient_funds"}
  }
  otherwise                  -> {
    expect response with status 200, body {"balance": balances[id] - amount}
    afterwards balances[id] becomes balances[id] - amount
  }
}
```

- **Arguments** are `<name> from <random>`, or `<name> from <alternative> or …` with the alternatives
  written in place, as in `order from orders or invalid orders`.
- **`do`**: every action has exactly one `do` line, its first. A request to the service is
  `do <protocol> <head> to <service>.<port> [with <field> <value>, …]`: the port is always named with the
  `service` block's name. A request to a dependency run from its image is `to <dependency>`, without a port
  (see [Infrastructure run from an image](#infrastructure-run-from-an-image)). The head is the protocol's own; what follows `with` are the request's fields,
  written as an `expect` line's are. For HTTP:
  `do http <METHOD> "<path>" to <service>.<port> [with headers {…}, body <value>]`. `{…}` in the path
  inserts a value, URL-encoded. A body is text, or JSON (below), which is sent as `application/json`.
  Requests are built from the arguments only. Each protocol's form is in [Protocols](#protocols).
- **Expectations**: one `expect response` line, or rules. Each `when <condition>` is tried in order
  against the state before the action, and `otherwise` is the last rule; exactly one applies. After a
  rule's `->` comes one `expect response` line, or a block `{ … }` with the `expect response` line, effect
  lines and `afterwards` lines that apply only when that rule matched.
- **`afterwards`** lines outside the rules apply whatever rule matched.

The framework chooses which actions to perform, with which arguments, and how many per test case. An
action that only reads, such as kv-store's `size`, has no `afterwards` lines:

```text
action size() {
  do http GET "/size" to kv_store.api
  expect response with status 200, body "{count(store)}"
}
```

The other `do` lines are `do graphql close <handle>`, which ends a subscription (see
[Subscriptions](#subscriptions)), and `do clock advance <duration>`, which moves time (see [Time](#time)).
An action that moves time has no other lines: a change to the model needs a request whose response shows
it.

Besides the response, `expect` lines can state what a request does to files and which requests it sends
(see [Effects](#effects)).

## Expectations

Every `expect` line is `expect <head> [within <duration>] [with <field> <value>, …] [answered with <field>
<pattern>, …]`: its head says what it checks, and a comma only separates the items of a list. `answered
with` is for a call to a dependency described by a specification (see
[Calls to the dependency](#calls-to-the-dependency)), and `eventually` before the line for what may come
after later steps (see [Eventually](#eventually)).

`expect response [within <duration>] [with <field> <value>, …]` checks what came back from the action's
`do` line. An action, or a rule, has at most one, and it may stand anywhere among the rule's `expect`
lines. A field that is left out is not checked, unless its protocol says what it must then be, as GraphQL
does for `errors`; a left-out `status` is not checked either. For `http` the fields are `status` (an
integer), `headers` and `body` (text, a JSON pattern, or an object or a list from the model, which the body
must equal as JSON); each protocol's are in [Protocols](#protocols). `any <name>` as a field's whole value,
as in `with status any code`, matches any value and gives it the name. `within <duration>`, after the head,
is the longest the request may take (see [Resources](#resources)).

```text
expect response with status 200, body store[key]
expect response within 100ms with status 204
```

### JSON bodies

A body in braces or brackets is JSON, written as JSON, with any expression in place of a value.

```text
expect response with status 200, body {"id": id, "balance": balances[id]}
```

- An object matches an object with **exactly** these fields. End it with `...` to allow other fields too:
  `{"id": id, ...}`.
- An array matches an array of the same length, element by element. End it with `...` to match an array
  that starts with these elements: `[...]` is any array, and `[{"path": ["a"], ...}, ...]` one whose first
  element has that `path`. `...` is for patterns only, not for values sent.
- An integer matches only a JSON number with that value, and text only a JSON string: `1000` does not
  match `"1,000"` or `"1000"`.
- A string's `{…}` interpolates any expression, including one that holds text of its own, as in
  `"t={hmac_sha256(secret, "{body}")}"`; write `\{` for a literal brace in a string.

### Values from the response

`any <name>` in a pattern matches any value there and gives it a name. `any <name> where <condition>`
matches only a value for which the condition holds. The condition runs to the end of the value: the `,`,
`]` or `}` after it, or the end of the line. In text it works the same way, as in `"/data/{any name where
name != id}"`, but a condition there cannot contain a string, since none can stand inside `{…}`.

```text
action open() {
  do http POST "/accounts" to accounts.api
  expect response with
    status 201,
    body {"id": any id where id > 0 and id not in issued, "balance": 0}
  afterwards balances[id] becomes 0
  afterwards id in issued
}
```

A condition may use every name its line binds, before or after it in the line: the line's conditions are
checked once the whole line has matched, so a condition on two names can follow either one's `any`. A
bound name can also be used in the rule's `afterwards` lines. A name bound but never used is an error:
write the value it must have instead.

## After an action

An `afterwards` line states what is true of the state after the action. Every expression, on either side,
means the state **before** the action; only what the line describes is the state after.

| Line | Meaning |
|---|---|
| `afterwards x becomes e` | `x` has the value `e` had before the action |
| `afterwards x[k] becomes e` | the entry `k` of the map `x` has that value |
| `afterwards x[k]["f"] becomes e` | the field `f` of the object that is the entry `k` of `x` has that value; the rest of the entry is unchanged |
| `afterwards k not in x` | `k` is not a key of the map `x`, or not an element of the set `x` |
| `afterwards k in s` | `k` is an element of the set `s` |
| `for each l in c [if <condition>] { afterwards x[e] becomes v }` | one such line for each element `l` of `c` that meets the condition, which both sides may read |

Everything the lines do not mention keeps its value. Lines that contradict each other are an error. When
they contradict each other only in some test cases, such as a transfer whose two accounts are the same, the
run reports a mistake in the specification with the smallest such case, and `pbt run` exits with 2.

```text
action transfer(source from ids, target from ids, amount from amounts) {
  do http POST "/transfers" to accounts.api with
    body {"from": source, "to": target, "amount": amount}
  when source not in balances    -> expect response with status 404, body {"error": "not_found"}
  when target not in balances    -> expect response with status 404, body {"error": "not_found"}
  when amount > balances[source] -> {
    expect response with status 409, body {"error": "insufficient_funds"}
  }
  // A transfer to the same account changes nothing.
  when source == target          -> {
    expect response with
      status 200,
      body {"from_balance": balances[source], "to_balance": balances[source]}
  }
  otherwise                      -> {
    expect response with
      status 200,
      body {"from_balance": balances[source] - amount, "to_balance": balances[target] + amount}
    afterwards balances[source] becomes balances[source] - amount
    afterwards balances[target] becomes balances[target] + amount
  }
}
```

## Names

`let <name> = <expression>` gives an expression a name
([ADR 0054](adr/0054-name-expressions-with-let.md)). The name stands for its expression wherever it is
used: replacing the name by the expression gives the same specification.

```text
action cancel(id from order_ids) {
  do http POST "/orders/{id}/cancel" to checkout.api
  let order = orders[id]
  let sku = order["sku"]
  let account = order["account"]
  when id not in orders               -> {
    expect response with status 404, body {"error": "not_found"}
  }
  when order["status"] == "cancelled" -> expect response with status 200, body order
  otherwise                           -> {
    expect response with status 200, body {...order, "status": "cancelled"}
    afterwards orders[id]["status"] becomes "cancelled"
    afterwards stock[sku]["available"] becomes stock[sku]["available"] + order["quantity"]
    afterwards balances[account] becomes balances[account] + order["amount"]
  }
}
```

- **At the top level**, among the declarations and in any order, a name sees states, `random`
  definitions, `now`, settings and other top-level names, and can be used everywhere, `do` lines and
  invariants included.
- **In an action**, a `let` line stands after the `do` line, or in a rule's or a `for each` block. It
  covers the lines after it in its block, and after the `do` line the action's `when` conditions too. It
  sees what is defined before it: the arguments, the names earlier lines bound, the element of a
  `for each` around it, and earlier names.
- **It is read where it is used**, against the state before the action, as every expression is. Above,
  `order` is read only by the rules after `id not in orders`, so it is never looked up when the order does
  not exist.
- **A name is a value.** Its expression has no `...`, `any` or `new`, which only patterns have, and a
  name has no parameters. An `afterwards` line starts with the state it changes; a name may stand in its
  keys and on the right, as `sku` does above.
- **Mistakes.** A name never used, used before its `let`, referring to itself, or already defined (as a
  state, a `random` definition, an argument, a bound name, a built-in operation or another `let`) is an
  error. A mistake inside a name, such as a type that does not fit, points into its `let` line, and a
  report shows the states its expression read.
- **What to name.** A rule the specification relies on, and a path or a record a reviewer would otherwise
  compare copy by copy; above a top-level name, a comment says what it means for the service. A value
  that is the same as another by coincidence, and anything used once, stay inline.

## Invariants

An invariant is a list of conditions on the model, one per line, that hold before the first action and after
every action. They are checked when the specification is loaded, against the starting state, and after each
action whose response met its expectations. The framework never chooses an invariant.

```text
invariant no_negative_balance {
  all(balances[id] >= 0 for each id in balances)
}

invariant balances_add_up {
  sum(balances[id] for each id in balances) == net
}
```

A failure is reported as an `invariant` violation, with the invariant, the action it followed and the
states it read. An invariant cannot send a request: anything that observes the service is an action, so
that the framework chooses when it happens, and the service still sees actions back to back.

Model invariants check the specification itself: `balances_add_up` catches a `transfer` that forgets to
change `source`, at the transfer. When the model holds only values the specification computed, as here, a
failure means the specification is wrong. When it holds values the service returned, it can also mean the
service is.

`pbt model-check` searches the model alone, with no service running, as `pbt run` does before its first
test case ([ADR 0058](adr/0058-search-the-model-for-a-path-to-each-rule.md)), and checks every invariant
after each of its steps. The search plays a service that does what the specification says: what its lines say the service
puts on a bus or sends to a queue goes into the imitations, a delivery takes what they hold, its calls to a
dependency described by a specification go to that dependency's imitation, whose answer the rules read,
and an `eventually` line happens at that step or a later one. An invariant it breaks is a mistake in the
specification, reported with the shortest sequence of steps found that breaks it ([ADR 0078](adr/0078-check-the-specification-s-model-for-invariants-it-breaks.md)). A condition the
model cannot evaluate, such as one comparing a value the service chose with a number, is checked only when
a service runs.

## Invalid input

`invalid <random>` draws a valid value of the definition and changes one thing in it, at one place in its
structure, so that the result is not a value of the definition:

| At | Changed to |
|---|---|
| any value | `null`, or a value of another JSON type: a boolean, an integer, a number with a fraction, text, a list, an object |
| an integer between `a` and `b` | `a - 1`, `b + 1` |
| text with a length | one character shorter or longer than allowed |
| text matching a pattern | text that does not match |
| literal alternatives | text that is none of them, such as one with its case changed |
| an object | without one of its fields that cannot be `absent`; with a field it does not have; an optional field present with a value of another type |
| a list | one element shorter or longer than allowed; with an element repeated where `unique` forbids it |

`<value> in <random>` holds when the value is one the definition can draw, and `not in` when it is not.
Together they state what the service does with any invalid input in one rule:

```text
action create(order from orders or invalid orders) {
  do http POST "/orders" to orders.api with body order
  when order not in orders -> expect response with status 400, body {"error": "invalid_request"}
  otherwise                -> { … }
}
```

- A definition used with `in` or `invalid` must describe **exactly** the values the service accepts, not a
  sample of them. If it is narrower, a value the service rightly accepts counts as invalid. The email in
  `orders.pbt` is written `[^@ \t\r\n]{1,64}@[^@ \t\r\n]{1,35}` for this reason.
- Neither may use a definition that uses `earlier`, `one of` or `invalid`, whose values depend on the test
  case.
- An argument drawn from `orders or invalid orders` has the type of `orders`. Reading a field that an
  invalid value lacks is a mistake in the specification, so the rule for invalid input comes first.
- Invalid input below the level of JSON values (bodies that are not JSON, a field written twice, lone
  surrogates) is not drawn.

## Protocols

A request line is `do <protocol> <head> to <service>.<port> [with <field> <value>, …]`, and an
`expect response` line names the response's fields. Each protocol declares its head, its request and
response fields and its settings ([ADR 0032](adr/0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md)); `pbt check`
reports a field a protocol does not have, with the ones it has.

Settings are given in a `protocol` block, shaped like the `service` block:

```text
protocol graphql {
  schema = "schema.graphql"
}
```

A setting's value is text, written out. One that names a file is relative to the specification.

### HTTP

`do http <METHOD> "<path>" to <service>.<port> [with headers {…}, body <value>]`

| Field | In | Meaning |
|---|---|---|
| `headers` | request | an object of header names and text, such as `{"Authorization": "Bearer {token}"}` |
| `body` | request | text, or JSON, sent as `application/json` |
| `status` | response | an integer |
| `headers` | response | an object pattern of headers: exactly those listed unless it ends with `...`, as any object pattern; names without regard to case, values as text patterns, so `{"Location": "/orders/{any id}", ...}` binds `id` and allows the headers every server adds |
| `body` | response | text, a JSON pattern, or an object or a list from the model |

HTTP has no settings.

### GraphQL

GraphQL over HTTP ([ADR 0033](adr/0033-graphql-in-the-dsl.md)). The document is written in the action,
normally as `"""…"""` text, and values reach it only through variables:

```text
action get_task(viewer from viewers, task from task_ids) {
  do graphql """
    query($task: ID!) {
      task(id: $task) { id title done }
    }
  """ to projects.api with
    variables {"task": task},
    headers {"Authorization": "Bearer {viewer}"}
  when task not in tasks -> expect response with status 200, data {"task": null}
  otherwise              -> {
    expect response with
      status 200,
      data {"task": {"id": task, "title": tasks[task]["title"], "done": tasks[task]["done"]}}
  }
}
```

| Field | In | Meaning | Left out of `expect response` |
|---|---|---|---|
| `variables` | request | a JSON object | |
| `headers` | request | as for HTTP | |
| `data` | response | a JSON value; `null` when the response has none | not checked |
| `errors` | response | a JSON list; `[]` when the response has none | `[]`: no errors |
| `status` | response | HTTP's | not checked |
| `headers` | response | HTTP's | not checked |

- **A document** holds exactly one operation and any fragments it uses. It is a constant: written out,
  without `{…}`. A `subscription` opens a subscription (see [Subscriptions](#subscriptions)).
- **`errors` is `[]` unless the line says otherwise**, so `expect response with data {"task": null}` also
  says that nothing went wrong. A `status` left out is not checked, so a specification that must rule out a
  `5xx` states `status 200`. To allow errors, state them, such as
  `errors [{"path": ["addTask"], "extensions": {"code": "NOT_FOUND"}, ...}]`, or `errors [...]` for any. An
  error object has `message` and `locations` too, so its pattern ends with `...`.
- **On the wire**: `POST` to the endpoint, with `Content-Type: application/json`, `Accept:
  application/graphql-response+json, application/json`, the headers given, and the body
  `{"query": …, "variables": …}`. A response that is not JSON with `data` or `errors` is a `response`
  violation.
- **Settings**: `endpoint`, the path, by default `"/graphql"`; `schema`, an SDL file; `subscriptions`, the
  transport for subscriptions, `"graphql-transport-ws"` and for now only that; `subscription_endpoint`,
  the path of its WebSocket, by default `endpoint`. With a schema, `pbt
  check` validates each document against it and reports mistakes at their place in the document; checks
  that the variables written are the document's, and that its required ones are given; and checks `data`
  patterns against the selection: a field the document does not select, `null` where the schema does not
  allow it, and an object without `...` that leaves out a field the document selects, which could never
  match.
- **Invalid variables** are sent as drawn. Apollo Server, for one, refuses a value of the wrong type with
  `400` and `BAD_USER_INPUT` before the service sees it, so a rule for invalid input states that.

### Subscriptions

A GraphQL `subscription` stays open across actions, and other actions cause its events
([ADR 0034](adr/0034-graphql-subscriptions-in-the-dsl.md)). An action opens one, and its `expect response`
line names a handle for it with `new`, which the model keeps like an id. The actions that cause events
state them as effect lines, one for each subscription that should hear of them, and an action with
`do graphql close` ends one.

```text
action subscribe(viewer from viewers, room from room_ids) {
  do graphql """
    subscription($room: ID!) {
      messageChanged(room: $room) { id text }
    }
  """ to rooms.api with variables {"room": room}, init {"authorization": "Bearer {viewer}"}
  when room not in owner -> {
    expect response within 100ms with
      errors [{"path": ["messageChanged"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise              -> {
    expect response within 100ms with subscription new s
    afterwards listening[s] becomes room
  }
}

action post(viewer from viewers, room from room_ids, body from texts) {
  do graphql """…""" to rooms.api with variables {"room": room, "text": body}, headers {…}
  …
  otherwise -> {
    expect response with
      status 200,
      data {"post": {"id": any id, "text": body}}
    where id not in room_of
    for each s in listening if listening[s] == room {
      expect event on s within 100ms with data {"messageChanged": {"id": id, "text": body}}
    }
    afterwards room_of[id] becomes room
  }
}

action unsubscribe(s from subscriptions) {
  do graphql close s
  afterwards s not in listening
}
```

| Field | Of | Meaning | Left out |
|---|---|---|---|
| `init` | the opening's request | a JSON object, sent as the `connection_init` payload | none is sent |
| `subscription` | the opening | the handle, named with `new <name>` | |
| `errors` | the opening | the errors of a refusal | `[]`: not refused |
| `data`, `errors` | an event | as in a response | `errors []` |
| `errors` | an end | the errors it ended with | `[]` |

- **The opening** has `subscription` and `errors` in place of a response's fields. Nothing acknowledges
  a subscription, so the line that binds the handle says with `within` how long it may take to come into
  effect, and the framework waits that long before the next action. If the service ends the subscription first, it is refused, with the errors it sent,
  whether in an `error` message or in events before `complete`.
- **A handle** is a value of its own kind: it can be compared, kept in the state and drawn with `one of`,
  and reports show it as `subscription#0`, `subscription#1`, in the order they were opened. It is never
  sent.
- **Events are effects** (see [Effects](#effects)), judged at the step during which they arrive, as every
  effect is ([ADR 0053](adr/0053-wait-out-every-effect-line-s-bound-before-the-next-step.md)). The
  framework reads every open subscription for the whole test case. A step with event lines lasts until
  their bounds have passed. A line still unmatched then is a `timeout` violation of its step; an event or an
  end that no line of the step takes is an `effect` violation of the step during which it arrived. Its check
  is named after the action that opened its subscription, so that shrinking keeps it however it was
  revealed.

  | Line | Matches one |
  |---|---|
  | `expect event on <handle> [within <duration>] [with data <pattern>, errors <pattern>]` | event on that subscription |
  | `expect end on <handle> [within <duration>] [with errors <pattern>]` | end of that subscription by the service: `complete`, or `error` with its errors |

  Event lines take `within` as other effect lines do; without it, the event must arrive before the step
  ends, once the service is done, which a service that sends events asynchronously may not have. `data` patterns are checked against the subscription's
  selection. An event line may bind a value with `any`, as any effect line may.
- **`do graphql close <handle>`** takes the place of an action's request. It sends `complete`, and gets no
  response, so the action has only effect lines and `afterwards` lines. The subscription's connection stays
  open, so that anything the service still sends on it is seen. Closing a subscription that has ended does
  nothing.
- **`do graphql disconnect <handle>`** takes its place too, as a client that goes away: it closes the
  subscription's WebSocket, with the close code `1001` and without `complete`, and nothing more is read
  from it. A service on `server` sees its socket close; behind an imitated gateway, what follows is the
  gateway's (see [API Gateway](#api-gateway))
  ([ADR 0048](adr/0048-imitate-api-gateway-in-front-of-lambda-functions.md)).
- **On the wire**: each subscription has a connection of its own: an HTTP upgrade to a WebSocket with the
  subprotocol `graphql-transport-ws`, with the request's `headers`, then `connection_init` with `init`,
  then, once the service acknowledges the connection, `subscribe` with the document and `variables`. A
  `ping` is answered with a `pong`. An upgrade the service refuses, or a WebSocket it closes, ends the
  subscription with one error that says so, with the HTTP status or the close code as its `code`. A
  `connection_ack` that has not come by the opening's `within` refuses it, with one error that says so.
- **Shrinking.** When the step that opened a subscription is deleted, its handle never enters the state,
  so later lines do not expect its events and an action that would draw it is not chosen.

## Time

A specification that uses `now` tests how the service behaves as time passes. The framework controls the
service's clock, so this needs isolation: `pbt run --no-isolation` refuses such a specification.

```text
random ttls = duration between 1s and 24h
random delays = duration between 1s and 28h or earlier ttls

// Time passes between requests.
action timestep(delay from delays) {
  do clock advance delay
}

action create(ttl from ttls) {
  do http POST "/sessions" to sessions.api with body {"ttl": seconds(ttl)}
  expect response with
    status 201,
    body {"token": any token, "expires_at": unix_seconds(now + ttl)}
  where token not in issued
  afterwards expiry[token] becomes now + ttl
  afterwards lifetime[token] becomes ttl
  afterwards token in issued
}
```

- **Durations** are amounts of time: a whole number and a unit, `ms`, `s`, `m` or `h`, such as `10s`.
- **Times** are instants. `now` is the current time of the test case; there are no time literals.
- **`now`** is a built-in state, the clock's, which the specification reads but does not set. Every test
  case starts at 2030-01-01 00:00:00 UTC, which `pbt run` reports. Time stands still unless an action
  moves it with `do clock advance <duration>`, as `timestep` above does; the duration is longer than
  nothing. `now` is always a whole number of seconds; moving it by anything else is a mistake in the
  specification. `afterwards now becomes …` is not allowed.
- **The service's clock** is set to `now` before every request.
- **`seconds(d)`** and **`unix_seconds(t)`** write a duration or a time in the form the service uses, as
  integers: the seconds of the duration, and the seconds since the Unix epoch of the time. A time or a
  duration in a JSON value, a path or interpolated text needs one of them. A value that is not a whole
  number of seconds is a mistake in the specification.

## Effects

A request can do more than answer: write files and send requests of its own. `expect` lines state those
effects too, one line each, beside the line for the response. The service runs in a VM that observes them,
so this needs isolation: `pbt run --no-isolation` refuses a specification with an effect line, other than
an event line (see [Subscriptions](#subscriptions)), which the framework reads itself.

```text
action put(key from keys, value from values) {
  do http PUT "/attachments/{key}" to attachments.api with body value
  when key not in store   -> {
    expect response with status 201, body ""
    expect file created at "/data/{any name}" within 100ms with contents value
    expect http POST "/events" to "hooks.test:80" with body {"event": "created", "key": key}
    afterwards files[key] becomes name
  }
  when store[key] == value -> expect response with status 200, body ""
  otherwise               -> {
    expect response with status 200, body ""
    expect file changed at "/data/{files[key]}" within 100ms with contents value
    expect http POST "/events" to "hooks.test:80" with body {"event": "replaced", "key": key}
  }
  afterwards store[key] becomes value
}
```

| Line | Matches one |
|---|---|
| `expect file created at <path> [with contents <value>]` | file that did not exist before the request and does after |
| `expect file changed at <path> [with contents <value>]` | file that existed before and after, and changed |
| `expect file deleted at <path>` | file that existed before the request and does not after |
| `expect http <METHOD> <path> to "<host>:<port>" [with headers <pattern>, body <value>]` | HTTP request the service sent |
| `expect connection to "<host>:<port>" [with contents <value>]` | TCP connection, for a protocol other than HTTP |

Each takes `within <duration>` after its head, as every `expect` line does.

- **Everything the request did.** A rule's `expect` lines are all the request may do. An effect that no
  line accounts for is an `effect` violation, and so is a line that no effect matched. A rule, or an
  action, with no effect lines writes no files and connects nowhere. This holds for every specification
  run in a VM, with or without effect lines.
- **Each line matches one effect**, so two notifications are two lines, or a `for each` block over two
  elements. A rule written on one line, after `->`, expects only the response; effects go in a block,
  beside its `expect response` line. In an
  action with `when` rules, effect lines outside the rules apply whatever rule matched, and cannot bind
  values.
- **Paths** are absolute. `{…}` inserts a value as it is (in an HTTP path, URL-encoded, as in a request
  line). `{any name}` matches one or more characters within one segment, never `/`, and binds them as text,
  for `where` and `afterwards` lines, as `any` does in a response. A path ending in `/...` matches anything
  below that directory, at any depth.
- **Contents and bodies** are matched like a response's body: text, a JSON pattern, or text with
  `{any name}`, which here matches any characters. Without `with contents` or `with body`, they are not
  checked.
- **Headers** of a request the service sent are matched like a response's: an object of the headers it
  must have, each text, `any name` or text with `{any name}`, names compared without case. The object is
  closed, so one that ends with `...` allows the others, such as `Host` and `Content-Length`. Without
  `headers`, they are not checked.
- **Destinations** are written out: a host name or an IPv4 address and a port. The framework answers every
  name the service looks up, so connections are matched by the name the service used, however it learned
  it. A connection to a destination that no line names is refused, and is still an effect. A destination
  is HTTP or not in the whole specification.
- **The framework's answers.** To an HTTP request it answers `204 No Content`; on any other connection it
  reads until the service closes its side, and answers nothing.
- **`any <name> where <condition>`** in an effect line's patterns adds a condition, which may use what the
  line and the response bound. Effect lines see what the response bound, too.
- **`for each <name> in <collection> [if <condition>] { … }`** repeats the effect lines and `afterwards`
  lines in its braces once for each element that meets the condition, with the element as `name`, such as
  one event for each subscription to a room (see [Subscriptions](#subscriptions)). A repeated line binds
  nothing, and so has no `where` of its own.
- **What counts.** The net change of the request: a temporary file created and renamed while the request
  was handled is not seen. Directories are not effects. What the service does while it starts is not an
  effect of any request.

`{any name}` in text also works in a response's `body`, such as `body "created {any id}"`.

### Eventually

Some effects of a step may come after later steps, such as a shipment a service sends when it gets round
to it. `eventually` before an effect line says so, in the action that causes it
([ADR 0052](adr/0052-expect-what-must-happen-later-with-eventually.md)):

```text
action place(id from ids) {
  do http POST "/orders/{id}" to shop.api
  when id in orders -> expect response with status 409
  otherwise         -> {
    expect response with status 201
    eventually expect http POST "/shipments" to "ship.test:80" with body {"order": id}
    afterwards id in orders
  }
}
```

- **What it matches** must happen at least once after the step's stimulus, at this step or a later one,
  and by the time the test case has settled. It matches one effect, as every effect line does, so a second
  shipment is an effect no line expects.
- **No `within`.** `within` bounds how fast a step's effects come, in the step itself; an `eventually` line
  is about order, not speed.
- **Which effect meets it.** An effect in a later step is paired with that step's own lines first, and
  with the lines earlier steps still owe after them, by one matching. The line's pattern should name what
  identifies its cause, such as the order a shipment is for, or an effect a later step caused can meet it.
- **Names and state.** The line sees the action's arguments and the response's values as the action saw
  them, and the state as it is after the action. A name it binds can be used only in a block after it,
  `-> { … }`, which is for what a dependency sends the service (see
  [What the dependency sends](#what-the-dependency-sends)); a line for the service's own effects binds
  nothing.
- **Settling.** After a test case's last step, the framework waits until the service is done, and reports
  a line that nothing has met as a `timeout` violation of the step that made it, "owed since step N". What
  else arrives then is not checked.

## Resources

A specification can bound the time a request takes, the time its effects take, and the memory the service
may use.

```text
service canvases {
  …
  memory_limit = 32MiB
}

action put(name from names, w from sides, h from sides) {
  do http PUT "/canvases/{name}" to canvases.api with body {"width": w, "height": h}
  when sum(width[n] * height[n] for each n in width) + w * h > 4194304 -> {
    expect response within 50ms with status 507, body {"error": "full"}
  }
  …
  otherwise                                                            -> {
    expect response within 100ms with status 201, body {"width": w, "height": h}
    expect http POST "/capture" to "analytics.test:80" within 50ms with
      body {"event": "canvas_created", "name": name}
    …
  }
}
```

- **`within <duration>`** on the `expect response` line is the longest the request may take, from the
  first byte of the request sent to the last byte of the response read, measured by the framework. Each
  rule has its own, so a refusal can be bound more tightly than the work it refuses. The duration is an
  expression over the arguments, the state and, like `where`, the values the line binds, such as
  `within 10ms + 1ms * n`. One that is not longer than nothing is a mistake in the specification.
- **It is the timeout.** The rule that applies is known before the request is sent, and so is its bound,
  unless it reads a value from the response. The framework waits that long and no longer: a response that
  does not come within it is a `timeout` violation, and the test case ends there. Without a bound, or with
  one that reads the response, the framework waits up to 5 s, and a request that takes longer is a
  `timeout` violation too.
- **`within` on an effect line** is the longest from the start of the step to the effect: an
  outbound HTTP request received in full, a connection opened, an event on a subscription, or a file in the
  state the line expects, contents included. **A step lasts until every bound of its effect lines has
  passed**, whether or not they have matched, and the service is done; the next step starts only then
  ([ADR 0053](adr/0053-wait-out-every-effect-line-s-bound-before-the-next-step.md)). Everything that
  arrives during a step is that step's, so an effect that comes late, or a second one that comes just after
  the first, is judged at the step that caused it. A `for each` line that stands for no line still holds
  its step for its bound, when the bound is the same for every element. Files are checked again, one check
  after another, until the line has matched; a file's time is when the first check that saw it so was sent.
  A bound sees the arguments, the state and the response's values, not its own line's. `within` on the
  `expect response` line does not hold the step: once the response has come, nothing more about it can
  arrive. Every step with a bounded effect line costs its largest bound in real time, so bounds should be
  as tight as the service allows.
- **Late or missing.** A bounded line that matched too late, or that nothing matched while everything the
  request did is accounted for, is a `timeout` violation naming the line. When something else happened
  instead, such as a file at another path, it is an `effect` violation, as without a bound. A line without
  a bound must have matched by the time the action ends, as before.
- **`memory_limit = <size>`** is a hard limit, as a container's: everything the service's processes are
  charged for, from the moment it starts, may never exceed it. The kernel first reclaims what it can, such
  as the page cache, and kills the service if that is not enough. That is a `resource` violation of the
  action that was running, and the test case ends there; a wrong response is reported first. A service
  killed before it is ready cannot be tested, and `pbt run` exits with 3. A runtime that sizes itself from
  its container's limit finds this one at `/sys/fs/cgroup`. The service's files are on a disk, so what it
  writes is page cache, as in a container.
- **Thrashing is running out of memory.** The service's own files, its interpreter's code among them, are
  page cache too, so a service whose memory reaches its limit loses them before it is killed, and reads
  them again as it runs: it thrashes, alive but slow. A step that misses a time bound while the service
  thrashed at its limit is a `resource` violation, not a `timeout`
  ([ADR 0077](adr/0077-report-a-missed-time-bound-while-the-service-thrashes-at-its-memory-limit-as-a-resource-violation.md)).
- **Sizes** are a whole number and a binary unit: `B`, `KiB`, `MiB` or `GiB`, such as `40MiB`. For now they
  appear only in the `service` block.
- **A limit needs a capacity.** A service that stores whatever it is sent fails under any limit once enough
  is sent. Its specification states the capacity the service enforces, as `canvases` refuses a `PUT` beyond
  4,194,304 pixels with `507`; then a leak shows where the model says there is room and the service has
  none.

`pbt run --no-isolation` refuses a specification with a `memory_limit`, which needs a VM, and runs one with
`within` on its responses.

A failure that depends on time or memory is shrunk towards its threshold, where noise decides. The shrunk
case is replayed three times; if any replay does not fail the same way, the cases shrinking accepted before
it are replayed, from the smallest up, and the report gives the first that fails every time, and how many
steps back it is.

## Imitated infrastructure

A service that uses infrastructure, such as a message queue, is tested with the framework playing it
([ADR 0037](adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
[ADR 0038](adr/0038-imitated-infrastructure-in-the-dsl.md)). The framework decides when another service
sends a message and when one is delivered, and whatever the infrastructure's contract leaves open, such as
a message delivered twice, out of order or with others, is a choice of the test case: it is replayed and
shrunk like any other, and a shrunk failure keeps only the departures it needs. The examples are from
[`fulfilment.pbt`](../corpus/fulfilment/fulfilment.pbt), whose service consumes orders from an SQS queue.

```text
service fulfilment {
  …
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env ORDERS_QUEUE_URL = "http://{sqs}/000000000000/orders"
}

dependency sqs {
  imitate sqs at "sqs.test:80"

  queue orders {
    visibility_timeout = 30s
  }

  queue shipments {
    name = "shipments.fifo"
    fifo = true
  }
}

action place(placement from placed) {
  do sqs send new m to sqs.orders with body placement
  afterwards placed_order[m] becomes placement["order"]
  …
}

action placement(m from one of placed_order) {
  do sqs deliver m from sqs.orders
  when … -> {
    expect response with deleted all(s in sqs.shipments for each s in placed_shipments[m])
    for each s in placed_shipments[m] {
      expect sqs send to sqs.shipments with body s, group placed_order[m]
    }
    for each l in placed_lines[m] {
      afterwards stock[l["sku"]] becomes stock[l["sku"]] - l["quantity"]
    }
    …
  }
  …
}
```

- **`dependency <name> { imitate <imitation> at "<host>:<port>" … }`** declares a dependency and the
  imitation that plays it. Its other lines are the imitation's settings, `<setting> = <value>`, and its
  resources, `<kind> <name> { <setting> = <value> … }`, or `<kind> <name>` for one without settings; each
  value is a literal of the setting's type. A string interpolates here as anywhere, so a literal brace is
  written `\{` or `\}`, as in a route's `key = "ANY /\{proxy+\}"`, or the string is written `"""…"""`.
  `pbt check` reports a kind or a setting the imitation does not have.
- **`at "https://<host>[:<port>]"`**, on port 443 unless it gives one, serves the imitation over TLS
  (ADR 0049), so that a service reaches it at the address it would use against the real infrastructure,
  such as `"https://sqs.eu-west-1.amazonaws.com"`, without a change. The framework makes a certificate
  authority for each run, and a certificate for the host, valid from 2000 to 2100 whatever the clock says.
  Before anything in a VM starts, the authority's certificate is added to each system bundle the image has
  (`/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/tls/certs/ca-bundle.crt`, `/etc/ssl/cert.pem`), which
  Go, OpenSSL, curl and Python read, and written to `/pbt/ca.pem`, which `NODE_EXTRA_CA_CERTS` names
  unless the service's `env` sets it. Runtimes with stores of their own, such as the JVM's, are not given
  it. A TLS handshake the service refuses is reported as a failure of the imitation's. Without isolation
  the name would be the real host's, so such a specification needs VMs. A dependency run from its image is
  reached at `"<host>:<port>"` only.
- **Entry points.** Some kinds of resource are entry points, such as a gateway's APIs (ADR 0048): a
  request line reaches one as `to <dependency>.<resource>`, and `{<dependency>.<resource>}` in another
  service's `command` or `env` stands for its address: in a VM, the resource's name under the host after
  `at`, at its port (`public.execute-api.test:80`); without isolation, a host port of its own. An
  imitation at an `https://` address serves its entry points over TLS too, with a certificate for
  `*.<host>` as well as its host, so that a function reaches `"https://{gateway.ws}"`; the
  specification's own request lines reach it in plain HTTP.
- **`{<dependency>}`** in `command` and `env` stands for the address the service reaches it at: in a VM,
  the one after `at`, as `<host>:<port>`, whose connections the VM's network passes to the imitation;
  without isolation, the host port the imitation listens on. An imitation runs on the host, so
  `pbt run --no-isolation` runs a specification with one, unless it is at an `https://` address.
- **`do <imitation> <operation> … to|from <dependency>.<resource> [with <field> <value>, …]`** is an
  action's stimulus. The operation, its head, its fields and the word before the resource are the
  imitation's: `to` a destination, `from` a source. A value in the head is an argument, or `new <name>` for
  a thing the step creates, such as the message a send creates, which the rest of the action reads as an
  argument. Values are built from the arguments.
- **An operation that does not involve the service**, such as `send`, is performed on the imitation at
  once. Values the infrastructure refuses from anyone, such as an empty message, are drawn again.
- **An operation that delivers to the service**, such as `deliver`, is chosen only when the contract
  allows a delivery, as when a queue has a message to deliver. What is delivered is the imitation's pick,
  and reaches the service when it next asks, so that what may happen next never depends on when its
  requests arrive: each thing goes to the action that takes it. Several things delivered at once, such as messages in one receive, are
  that many actions in one step, in the order delivered, each seeing the model as the one before left it;
  a report shows them on one line, with the choice points at which the infrastructure departed from what
  it usually does, such as `(redelivery)`. What those actions expect is checked under the delivery's name,
  such as `sqs deliver on orders`, since a consumer may handle what comes together as one, and shrinking
  may change which of them sees a failure first.
- **What an action takes** ([ADR 0062](adr/0062-read-a-delivered-message-and-address-an-imitated-service.md))
  is what its argument can be drawn as, with `one of <state>`, for an action with that one argument, as
  `m` in `action handle(m from one of sent)`; or what meets the patterns after its delivery line's `with`,
  for an action with no arguments. The patterns are on the fields of the operation that put the thing, all
  of one: an EventBridge event's `source`, `detail_type` and `detail`, also when a rule sent it to a queue,
  or a message's `body`, `group`, `deduplication` and `attributes`. They are patterns as an effect line's
  are, with `any`, `where` and `...`, and a field left out is not checked. What they bind, the rest of the
  action reads, its rules included. The slot is then `any <name>`, which names the thing, or left out:
  `do sqs deliver from sqs.inbox with source "pluto.auth@UserCreated", detail {"userId": any person, ...}`.
- **A thing more than one action takes** is a mistake in the specification. **A thing no action takes**
  breaks what its consumer relies on: when the service put it, it is an `effect` violation naming the step
  that put it; when the specification put it, with a `do` line, it is a mistake in the specification.
- **The step ends when the service is done**: every imitation has nothing left to do, such as no message
  delivered and not yet deleted, or every Lambda event source reading it waits for messages again, and the
  service has sent nothing new for a moment. The `expect response`
  line's `within` bounds how long that may take, 5 s without it; a service that is not done in time fails
  with `timeout`. Every action waits so, whatever its stimulus, since a request can make the service use
  its dependencies too.
- **`expect response`** after a `do` line on a dependency checks the operation's result fields, which the
  imitation declares, as a response's are checked, once the step has ended. An operation may have no
  `expect response` line.
- **`expect <imitation> <observation> … to <dependency>.<resource> [with <field> <pattern>, …]`**, in any
  action, is an effect line for calls the service made to the dependency. Like every effect line it
  matches exactly one call, whatever the infrastructure did with it; a call and its retries after attempts
  the service saw fail are one call, and no imitation makes a call fail yet. Fields it leaves out are not
  checked. Every call needs a line and every line a call, among all the actions of the step, or it is an
  `effect` violation. It may stand in a `for each` block.
- **Its fields are patterns**, as every effect line's are: `any <name>`, with `where` if need be, a JSON
  pattern for a body or a detail, whose objects and lists may end with `...`, and text with
  `{any <name>}`, as in `detail {"order": o, "at": any at, ...}`. What a line binds can be used in the
  rule's `afterwards` lines. A line that binds takes the first call of the step it describes that no other
  such line took, and a line in a `for each` block binds nothing.
- **`new <name>` in an effect line's head**, where the observation names what the call created, such as
  `expect eventbridge put new e to eventbridge.shop with …`, binds its handle for the rule's `afterwards`
  lines, so that what one service sends can be delivered to another
  ([ADR 0047](adr/0047-imitate-eventbridge-and-route-between-imitations.md)). It is taken as any line that
  binds takes its call. A call the infrastructure refused still matches, and its handle is never
  delivered. The slot may be left out, as in `expect eventbridge put to eventbridge.shop with …`.
- **Routing between dependencies.** A resource may send what it gets to a resource of another dependency,
  as an EventBridge rule's target sends events to an SQS queue, or to a function, which its platform
  invokes. What the service or an action put in during a step is routed at the start of the next one, and
  what the target makes of it keeps its handle: an event `e` routed to a queue is delivered with
  `do sqs deliver e from sqs.inbox`. Two copies of one thing in one queue are two deliveries of the same
  handle, as a message delivered again is.
- **`<dependency>.<resource>`** is what the dependency holds of a resource, read as it is once the step
  has ended, in rules, `expect` lines and invariants.
- **A handle**, such as a message, is a value of its own kind: it can be compared, kept in the state and
  drawn with `one of`, and is shown as `message#0`, `message#1`, in the order they were made. It is never
  sent.
- **A request the imitation does not implement** is an `imitation` finding, reported with the smallest
  case that shows it, not a violation of the specification. It is answered `501`, never with a made-up
  success.

### SQS

`imitate sqs` is Amazon SQS over the AWS JSON 1.0 protocol that current AWS SDKs use: `GetQueueUrl`,
`SendMessage`, `SendMessageBatch`, `ReceiveMessage`, `DeleteMessage`, `DeleteMessageBatch`,
`ChangeMessageVisibility`, `ChangeMessageVisibilityBatch` and `GetQueueAttributes`, with any credentials,
and messages' attributes ([ADR 0055](adr/0055-imitate-sqs-message-attributes.md)).

| | |
|---|---|
| Settings | `account` (`"000000000000"`), `region` (`"eu-west-1"`) |
| Resource | `queue`, with `name` (the resource's), `fifo` (`false`), `visibility_timeout` (`30s`), `delay` (`0s`), `receive_wait` (`0s`), `maximum_message_size` (`262144`), `retention`, `content_based_deduplication` (`false`), `deduplication_scope` (`"queue"` or `"message_group"`) |
| `do sqs send new <message> to <dependency>.<queue> with body <value>[, group <text>][, deduplication <text>][, attributes <object>]` | another service sends a message; text is sent as it is, anything else as JSON |
| `do sqs deliver [<message> \| any <message>] from <dependency>.<queue> [with <field> <pattern>, …]` | the service's receive gets messages; result field `deleted`: whether the service deleted the message before it was done with the step |
| `expect sqs send to <dependency>.<queue> [with body <pattern>, group <text>, deduplication <text>, attributes <pattern>]` | the service sent a message, alone or in a batch |
| `sqs.<queue>` | the bodies of the messages in the queue, oldest first, those in flight included; a body that is JSON is read as its value |

A receive waits, as a long poll does, until a delivery answers it, or its wait time passes on the service's
clock. A delivery's choices: which visible message comes first (the oldest), whether a message already
deleted is delivered again (standard queues only, and always when nothing else is visible), and how many
more come with it, up to ten; those beyond what a receive asks for come with the next. A FIFO queue delivers each group in order, with one batch of a group in flight at a time, and
drops a message whose deduplication id it has seen within five minutes. Faults, dead-letter queues and SNS
are not imitated yet.

A message's attributes are an object, each field one attribute: text is a `String` attribute and an
integer a `Number`. `attributes` on `do sqs send` gives them; any other value, or empty text, is a mistake
in the specification, reported when the send is performed. On `expect sqs send` it is a pattern, matched
as any object pattern is: exactly the attributes it names unless it ends with `...`, so that
`{"taskName": "ApproveReferralGrant", ...}` allows others, and `"5"` does not match a `Number` of 5. A line
without it does not check attributes. A receive gets the attributes it names, with their digest, as from
SQS, and a function on `lambda` gets them all in each record's `messageAttributes`. `sqs.<queue>` holds
bodies only. A `Binary` attribute, a custom type, a `Number` that is not a 64-bit integer, more than ten
attributes on a message and message system attributes are not imitated: a send with one is an `imitation`
finding.

### EventBridge

`imitate eventbridge` is Amazon EventBridge over the AWS JSON 1.1 protocol that current AWS SDKs use, found
through `AWS_ENDPOINT_URL_EVENTBRIDGE`: `PutEvents`, with any credentials
([ADR 0047](adr/0047-imitate-eventbridge-and-route-between-imitations.md)). Rules and targets are written
as the deployment declares them, such as Terraform's `aws_cloudwatch_event_rule` and
`aws_cloudwatch_event_target`.

```text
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

  target loyalty {
    rule = parcels
    function = loyalty
  }
}
```

| | |
|---|---|
| Settings | `account` (`"000000000000"`), `region` (`"eu-west-1"`) |
| Resource `bus` | `name` (the resource's); there is no `default` bus unless declared |
| Resource `rule` | `bus`, a bus of the dependency (required); `pattern`, an EventBridge event pattern as JSON (required) |
| Resource `target` | `rule` (required); exactly one of `queue`, an SQS queue of another dependency, and `function`, a service on `lambda`; `group`, a FIFO queue's message group; at most one of `input` (a constant JSON value), `input_path` (a JSONPath, such as `"$.detail"`), and `input_paths` with `input_template`; without them the target gets the event's envelope |
| `do eventbridge put new <event> to <dependency>.<bus> with source <text>, detail_type <text>, detail <object>[, resources <list>]` | another service puts an event |
| `do eventbridge deliver [<event> \| any <event>] to <dependency>.<target> [with <field> <pattern>, …]` | for a target that names a function, its platform invokes it with the event; result field `succeeded`: whether the invocation returned without an error or a timeout |
| `expect eventbridge put [new <event>] to <dependency>.<bus> [with source <text>, detail_type <text>, detail <pattern>, resources <list>]` | the service put an event, alone or with others in one call |
| `eventbridge.<bus>` | the events the bus accepted, oldest first, each as `{"source": …, "detail-type": …, "detail": …}`; of a rule, those it matched; of a target, those it was sent |

A pattern means what it means to AWS, in the whole of its language: values, `prefix`, `suffix`,
`equals-ignore-case`, `wildcard`, `anything-but`, `numeric`, `exists`, `cidr` and `$or`; `pbt check`
reports one AWS would refuse. An event's envelope has `version`, `id`, `detail-type`, `source`, `account`,
`time` (the service's clock when it was put), `region`, `resources` and `detail`. A target that names a
queue sends the queue a message whose body is what its input makes of the event, with the event's `id` as
its deduplication id.

`PutEvents` takes at most ten entries and 256 KiB, and refuses a larger call as a whole; an entry without
`Source`, `DetailType` or `Detail`, with a `Detail` that is not a JSON object, or for a bus that is not
declared, fails on its own, listed in `Entries` with its `ErrorCode`. Routing's choices: whether an event
waits for a later step, in which order the events routed together reach their targets, and whether a target
gets an event twice. Scheduled rules, other targets, a target's retry policy and dead-letter queue,
archives and faults are not imitated.

### API Gateway

`imitate api_gateway` is Amazon API Gateway in front of Lambda functions
([ADR 0048](adr/0048-imitate-api-gateway-in-front-of-lambda-functions.md)). Its APIs are entry points, and
their routes, authorizers and gateway responses are written as the deployment declares them, each naming
its API.

```text
dependency gateway {
  imitate api_gateway at "execute-api.test:80"
  rest_api public

  route proxy {
    api = public
    key = "ANY /\{proxy+\}"
    function = echo
  }

  route preflight {
    api = public
    key = "OPTIONS /\{proxy+\}"
    mock_status = 204
    response_headers = {"Access-Control-Allow-Origin": "*"}
  }

  gateway_response cors {
    api = public
    type = "DEFAULT_4XX"
    headers = {"Access-Control-Allow-Origin": "*"}
  }

  authorizer users {
    api = public
    type = "cognito_user_pools"
    user_pool = cognito.users
  }

  route me {
    api = public
    key = "GET /me"
    function = echo
    authorizer = users
  }

  websocket_api ws

  route connect {
    api = ws
    key = "$connect"
    function = socket
  }

  route messages {
    api = ws
    key = "$default"
    function = socket
  }
}
```

| | |
|---|---|
| Settings | `region` (`"eu-west-1"`), `account` (`"000000000000"`) |
| Resource `rest_api` | an entry point; `stage` (`"default"`) |
| Resource `http_api` | an entry point; `stage` (`"$default"`) |
| Resource `websocket_api` | an entry point; `stage` (`"default"`); `route_selection`, a field of a message's JSON body, `"$request.body.<field>"` (`"$request.body.action"`) |
| Resource `route` | `api`, a `rest_api`, `http_api` or `websocket_api` of the dependency (required); `key` (required): on a REST or HTTP API `"<METHOD> <path>"` with `ANY`, `{<name>}` and a last `{<name>+}`, and on an HTTP API also `"$default"`, which takes what no other route does; on a WebSocket API `"$connect"`, `"$disconnect"`, `"$default"` or a value of the route selection expression; either `function`, a service on `lambda`, which it invokes through a Lambda proxy integration, or, on a REST API, `mock_status`, which it answers itself, with `response_headers` and no body; `timeout` (`29s`, between `50ms` and `29s`, or `30s` on an HTTP API); `respond` (`false`), on a WebSocket API's message route, whether the function's result is sent to the client; `authorizer`, an authorizer of the route's REST or HTTP API, which a request passes first |
| Resource `authorizer` | `api`, a `rest_api` or `http_api` (required); `type`, `"cognito_user_pools"` on a REST API and `"jwt"` on an HTTP API (required); `user_pool`, a pool of an imitated Cognito, as `cognito.users` (required); `header`, where the token is (`"Authorization"`) |
| Resource `gateway_response` | `api`, a `rest_api` (required); `type`, one of `"DEFAULT_4XX"`, `"DEFAULT_5XX"`, `"MISSING_AUTHENTICATION_TOKEN"`, `"UNAUTHORIZED"`, `"INTEGRATION_TIMEOUT"` and `"INTEGRATION_FAILURE"` (required); `headers`, added to the gateway's own answers of that type, or of that class for a `DEFAULT_` type |
| Choice points | `disconnect`, when a client goes away or a function deletes its connection: `$disconnect` invoked, or not; and through each function, its platform's own |

A request line's path is the path on the API's own domain, without the stage, as a client sees it behind a
custom domain. The route a request takes follows API Gateway's precedence: the most specific path, a
segment written out before a parameter and a parameter before a greedy one, then its route for the method,
or else for `ANY`. A route's function is invoked through its platform, as through a function URL: in one
environment, a new one first if the step draws it, within the function's `timeout`. It is reached by the
route alone, without a `url` or an `event_source`.

A REST API invokes it with payload format 1.0: `resource`, `path`, `httpMethod`, `headers` with the names
as the client sent them and a repeated header's last value, `multiValueHeaders`, `queryStringParameters`
and `multiValueQueryStringParameters`, `pathParameters`, `stageVariables` (`null`), `requestContext` with
the resource path, method, stage, a request id, the domain the client used and `identity.sourceIp`, `body`,
and `isBase64Encoded` (`false`). Its answer is the response's `statusCode`, `headers` and
`multiValueHeaders`, and `body`, with `Content-Type: application/json` unless the response sets one. The
gateway answers on its own, with the headers of the API's gateway responses: `403` `{"message": "Missing
Authentication Token"}` for a path no route takes; `502` `{"message": "Internal server error"}` for a
response that is not a JSON object with an integer `statusCode` and a text `body`, and for a function error
or timeout; `504` `{"message": "Endpoint request timed out"}` when the route's timeout passes first, while
the function goes on until its own.

A route with an `authorizer` takes the token from its header, as it is, and the gateway asks the user pool
to check it, as `do cognito check` does, with `token_use` `"id"`. A request without one, or with one the
pool does not accept, is answered `401` `{"message": "Unauthorized"}`, with the headers of the API's
`UNAUTHORIZED` or `DEFAULT_4XX` gateway response, and the function is not invoked. A token it accepts gives
its claims in `requestContext.authorizer.claims`, each as text: `true` as `"true"`, a list such as
`cognito:groups` joined with commas, and `exp` and `iat` as Java writes a date, `Tue Jan 01 00:00:00 UTC
2030`.

An HTTP API invokes its function with payload format 2.0, as a function URL does, with `routeKey` and
`requestContext.routeKey` the route's key, `pathParameters`, and its `stage` and `apiId`, and reads the
response as a function URL's is read: a response that is JSON without a `statusCode` is answered `200`
with the JSON as its body. It answers on its own, as `{"message": …}`: `404` `Not Found` for a path no
route takes, `500` `Internal Server Error` for a response it cannot read or a function error, and `503`
`Service Unavailable` past the route's timeout. A `jwt` authorizer takes the token from its header, with or
without `Bearer `, and accepts an ID token or an access token the pool accepts, as `do cognito check` does
with `token_use` `"any"`; it refuses others with `401` `{"message": "Unauthorized"}`. A token it accepts
gives its claims in `requestContext.authorizer.jwt.claims`, each as text, a number as it is written and a
list as `[a b]`, and an access token's `scope` in `requestContext.authorizer.jwt.scopes`.

A WebSocket API holds each client's WebSocket. A subscription opened `to gateway.ws` upgrades to one, and
the gateway invokes `$connect` with the upgrade's headers and query; the upgrade is accepted, with the
headers the function's response gives, such as the `Sec-WebSocket-Protocol` it chose, when its `statusCode`
is `2xx` or it gives none, and refused with its status otherwise, `502` on a function error and `504` past
the route's timeout. Each message invokes the route whose key is the value of the route selection
expression's field, or `$default`, with `requestContext`'s `routeKey`, `eventType`, `connectionId`,
`messageId`, `domainName`, `stage`, `apiId`, `requestId` and `connectedAt`, `body` and `isBase64Encoded`;
a message no route takes is answered `{"message": "Forbidden", …}`. The function's result is sent to the
client only on a route with `respond`; a function error or timeout always is, as
`{"message": "Internal server error", "connectionId": …, "requestId": …}`. A client receives what any
function posts through the **Management API**, at the API's own address (`"http://{gateway.ws}"`), on
`/@connections/<id>` with or without the stage before it: `POST` sends its body as one message, `GET`
describes the connection, and `DELETE` closes it. A connection that is not open answers `410` with
`x-amzn-ErrorType: GoneException`. Credentials are not checked.

A client that goes away, with `do graphql disconnect`, a connection a function deletes, and one the gateway
closes, after 10 minutes without a message or 2 hours open on the service's clock, or for a message over
128 KB, ends the connection, and `$disconnect` is invoked with `disconnectStatusCode` and
`disconnectReason`, or not: that is the `disconnect` choice, 0 being invoked, which the step that
disconnects draws, and which a report shows as `(no $disconnect)` on its line. The step ends once every
invocation the gateway made is done. A WebSocket API has no Cognito authorizer, as on AWS, and API
Gateway's control plane is outside what is imitated.

### Cognito

`imitate cognito` is Amazon Cognito user pools and their app clients
([ADR 0049](adr/0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md)). It is usually put at
AWS's own address, served over TLS, so that a service that builds a pool's issuer from its id, as
`aws-jwt-verify` does, finds the keys there without a change.

```text
dependency cognito {
  imitate cognito at "https://cognito-idp.eu-west-1.amazonaws.com"

  user_pool users {
    id = "eu-west-1_notices"
  }

  client app {
    pool = users
    id = "notices-app"
    auth_flows = ["user_password"]
  }
}
```

| | |
|---|---|
| Settings | `region` (`"eu-west-1"`), `account` (`"000000000000"`) |
| Resource `user_pool` | `id` (`"<region>_<name>"`): `<region>_` and letters and digits |
| Resource `client` | `pool`, a user pool of the dependency (required); `id` (the resource's name); `auth_flows`, among `"user_password"`, `"admin_user_password"`, `"custom_auth"` and `"refresh_token"` (all four; [ADR 0050](adr/0050-let-a-cognito-client-allow-the-admin-password-flow.md)); `id_token_validity` and `access_token_validity` (`1h`), `refresh_token_validity` (`720h`) |
| `do cognito create_user to <dependency>.<pool> with username <text>[, password <text>][, attributes <object>][, groups <list>]` | an administrator creates a user with a permanent password; result fields `created`, false when the username is taken, and `sub` |
| `do cognito sign_in to <dependency>.<client> with username <text>, password <text>` | the app signs a user in with `USER_PASSWORD_AUTH`; result fields `signed_in`, `id_token`, `access_token` and `refresh_token` (`null` unless signed in), and `challenges` |
| `do cognito refresh to <dependency>.<client> with token <text>` | the app uses a refresh token; the same result fields, with no new refresh token, as Cognito gives none |
| `do cognito sign_out to <dependency>.<pool> with token <text>` | the user of an access token signs out everywhere: their refresh tokens stop working, but tokens already issued verify until they expire |
| `do cognito forge from <dependency>.<pool> with token <text>` | result field `token`: a token the pool issued, with one defect the test case chooses (below) |
| `do cognito check to <dependency>.<pool> with token <text>[, token_use <text>]` | result fields `accepted` and `claims`: whether the pool accepts the token as one of its `token_use` tokens (`"id"`), signed with its keys, issued by it to one of its clients and not expired, as an API Gateway authorizer asks it |
| `expect cognito create_user to <dependency>.<pool> [with username <text>, attributes <object>, groups <list>]` | the service created a user (`AdminCreateUser`); `attributes` are those it gave, as text |
| `expect cognito update_user to <dependency>.<pool> [with username <text>, attributes <object>]` | the service changed a user's attributes (`AdminUpdateUserAttributes`): those it gave |
| `expect cognito delete_user to <dependency>.<pool> [with username <text>]` | the service deleted a user (`AdminDeleteUser`) |
| `expect cognito sign_out to <dependency>.<pool> [with username <text>]` | the service signed a user out everywhere (`GlobalSignOut`, `AdminUserGlobalSignOut`) |
| `cognito.<pool>` | the pool's users, in the order they were created, each `{"username": …, "sub": …, "attributes": …, "groups": …, "enabled": …}` |

A pool's tokens are signed with RS256, by two keys, one for ID tokens and one for access tokens, made from
the pool's id so that a replay signs the same, and served at `GET /<pool id>/.well-known/jwks.json`, with
the pool's `openid-configuration` beside them. Their issuer is `<address after at>/<pool id>`, and their
times are the service's clock. An ID token has `sub`, `aud` (the client's id), `iss`, `token_use` `"id"`,
`cognito:username`, `auth_time`, `iat`, `exp`, `jti`, `origin_jti`, `cognito:groups` when the user has
groups, and the user's attributes, `email_verified` and `phone_number_verified` as booleans and the rest as
text; an access token has `client_id`, `scope`, `username` and `token_use` `"access"`. A `sub` is made from
the order in which the pool's users were created.

`forge`'s defect is the choice point `defect`, which shrinks towards the first: a claim changed after
signing (`exp` moved a day later); signed with a key the pool does not have; `alg: none`, without a
signature; signed with HMAC, with the pool's public key in PEM as the secret; issued by another pool in the
same region, whose keys are served at its issuer as any pool's are; expired an hour before the service's
clock. The report names it on the step's line, such as `forge (forged: alg none)`.

Services reach Cognito's API at the same address, over AWS JSON 1.1 with any credentials, as an AWS SDK
does with no endpoint configured: `InitiateAuth` and `AdminInitiateAuth` with a password
(`USER_PASSWORD_AUTH`, which a client allows with `"user_password"`, and `ADMIN_USER_PASSWORD_AUTH` or
`ADMIN_NO_SRP_AUTH`, which it allows with `"admin_user_password"`; a flow it does not allow is refused with
`InvalidParameterException`) or a
refresh token, `RespondToAuthChallenge` and `AdminRespondToAuthChallenge` for `NEW_PASSWORD_REQUIRED`,
`AdminCreateUser`, `AdminGetUser`, `AdminUpdateUserAttributes`, `AdminDeleteUser`, `AdminSetUserPassword`,
`AdminAddUserToGroup`, `GetUser`, `GlobalSignOut`, `AdminUserGlobalSignOut` and `RevokeToken`. A user
created with a temporary password must choose another before signing in; a user is found by username or by
`sub`; errors are Cognito's, such as `NotAuthorizedException` for a wrong password or an unknown user, and
`UsernameExistsException`. `GetUser` and `GlobalSignOut` refuse an access token whose user has signed out
since it was issued. Any other operation, `USER_SRP_AUTH`, and custom authentication with the pool's
triggers are outside what is imitated.

## Infrastructure run from an image

A dependency that the framework does not imitate, such as a database, runs from its own image, in a VM of
its own, beside the services ([ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)).
The framework controls what surrounds it, its clock, its network and its reset between test cases, and
nothing inside it: what it does is its own, and nothing in it is a choice of the test case. The examples are
from [`notes.pbt`](../corpus/notes/notes.pbt), whose service keeps its notes in DynamoDB.

```text
service notes {
  …
  env AWS_ENDPOINT_URL = "http://{dynamodb}"
  env NOTES_TABLE = "{dynamodb.table}"
  …
}

dependency dynamodb {
  run "amazon/dynamodb-local@sha256:7c1c…" at "dynamodb.test:8000"
  command = ["java", "-jar", "DynamoDBLocal.jar", "-inMemory", "-disableTelemetry", "-port", "8000"]
  ready_timeout = 30s

  // Creates the table, with a generated name, with the AWS CLI.
  setup {
    image = "amazon/aws-cli@sha256:f0dc…"
    layer "setup" at "/setup"
    command = ["sh", "/setup/create.sh", "http://{dynamodb}"]

    output table
  }
}

action write_elsewhere(user from users, id from ids, content from texts) {
  do http POST "/" to dynamodb with
    headers {"X-Amz-Target": "DynamoDB_20120810.PutItem", …},
    body {"TableName": dynamodb.table, "Item": {"user": {"S": user}, "id": {"S": id}, "text": {"S": content}}}
  expect response with status 200
  afterwards notes[{"user": user, "id": id}] becomes content
}
```

- **`dependency <name> { run "<image>" at "<host>:<port>" … }`** declares a dependency run from an OCI image.
  Its other lines are those of a `service` block that say what runs, with the same meanings and defaults:
  `layer`, `workdir`, `command`, `env`, `ready_timeout` and `memory_limit`. It has no `platform`: it is
  reached at the address after `at`, and is ready once that port accepts a connection.
- **`{<dependency>}`** in `command` and `env` stands for its address, as for an imitated dependency. A run
  dependency's own `command` and `env` may name dependencies, but no service, since the dependencies start
  first.
- **`setup { … }`**, at most one, is a program run once, after every run dependency is ready and before
  any service starts, to create what the services expect to find, such as tables. It has the same lines as
  the dependency, each optional, and `output <name>` lines. With an `image`, it runs in a VM of its own; without
  one, `command` runs on the host, from the specification's directory unless `workdir` says otherwise, in
  an environment cleaned of the host's AWS credentials. Its `ready_timeout` is how long it may take. A setup
  that fails, or does not write every output it declares, stops the run with its output.
- **Outputs.** The setup writes a JSON object to the file `PBT_OUTPUTS` names, with a value for each
  `output`: values it generated, such as a table's name. `{<dependency>.<output>}` in a service's
  `command` or `env` stands for one, a text as it is and any other value as JSON, and
  `<dependency>.<output>` in an expression is its value, anywhere a value can be used. An output keeps its
  value for the whole run.
- **`do <protocol> … to <dependency>`** sends it a request, as another part of the system would, such as
  another service writing to a table they share. Its `expect response` line checks the dependency's answer.
- **Connections to it are not effects**, as traffic between services is not, and its files are its own.
- **Running it.** The run dependencies start first, each in a VM of its own; then the setups run; then the
  services start, and can reach the dependencies while they do. Once every service is ready, every VM is
  saved: the services first, after every connection they hold to a dependency is closed, as a server closes
  an idle one, then the dependencies. Every test case restores them all, so each starts with the table as
  the setup left it and the services found it. Every VM has the test case's clock.
- `pbt run --no-isolation` refuses a specification with one, which needs a VM.

## Dependencies described by a specification

A dependency with a specification of its own, such as a third party's API or another of a team's
services, is described by that specification
([ADR 0031](adr/0031-imitated-dependencies-in-the-dsl.md),
[ADR 0064](adr/0064-name-a-dependency-s-specification-instead-of-saying-it-is-imitated.md)). How it is
played is the run's choice: it is imitated from the specification, unless the run names that file too and
runs it live (see [Several specifications run together](#several-specifications-run-together)). The
examples are from [`deposits`](../corpus/deposits/deposits.pbt), whose payment provider is described by
[`provider.pbt`](../corpus/deposits/provider.pbt).

```text
dependency provider {
  specification "provider.pbt"
  webhook_url = "http://{deposits.api}/webhooks/provider"
  secret = "whsec_test"
}
```

- **`specification "<file>"`** names the specification, relative to this one. The framework places each of its
  ports, at a host of its own ([ADR 0062](adr/0062-read-a-delivered-message-and-address-an-imitated-service.md)),
  and the service reaches it only through `{…}` in `command` and `env`: `{<dependency>.<port>}`, or
  `{<dependency>}` for the same address, when one of the specification's services is reached over HTTP;
  `{<dependency>.<service>.<port>}` when several are, as in `{store.admin.public}`
  ([ADR 0061](adr/0061-imitate-a-service-from-its-real-specification.md)). An effect line names a port
  the same way after `to`. An `at` is a mistake, and so is `{<dependency>}` with several services.
  The other lines give each `setting` of the specification a value. A setting's value is text, in which
  `{<service>.<port>}` stands for where that port is reached. A setting the specification does not
  declare, and one it declares without a value, are mistakes.
- **The dependency's specification** is the service's own, which tests it, or a stand-in specification:
  one written only to imitate the service, which nothing checks against it.
- **It is an ordinary specification**, of services on any platform. Each port of a
  service reached over HTTP, a `server` platform's ports and a function's `url`, answers requests, and a
  request is matched against the actions of the service whose port it reached. A `service` block
  declares `setting <name>` for each value its user gives, read by name in its actions as
  text. A service with settings may have no `image`: it can then only be imitated.
- **What is imitated**: its request lines, rules, `expect response` lines and `afterwards` lines. Its effect
  lines are not performed. Its images, `command`s, `setup`s and the dependencies it runs from an image are
  not used, nor are the dependencies it imitates from specifications of their own.
- **Its infrastructure joins the run's** ([ADR 0061](adr/0061-imitate-a-service-from-its-real-specification.md)):
  each queue and bus it declares is the run's of the same name in AWS, in a dependency of the same
  imitation and account, and its other resources, such as an EventBridge rule and its target, are added to
  that dependency, or to one of their own when the run has none. One queue or bus declared unlike the run's
  declaration of it is a mistake in the specifications. A target that invokes one of its functions is not
  imitated yet.
- **What reaches one of its consumers**, a delivery action on one of its queues, is taken at a step
  boundary the test case chooses, among the queues with something new waiting, and shrinks towards a test
  case without it; it may take a message it took before. The report shows it as a step of its own, such as
  `people: deliver UserCreated (from sign_up#1)`. The message goes to the action that takes it, which reads
  it with patterns ([ADR 0062](adr/0062-read-a-delivered-message-and-address-an-imitated-service.md)), and
  the imitation applies the action's rule and `afterwards` lines. What none takes is an `effect` violation
  when the service put it, and a mistake in the specifications when a specification did. What is never
  taken is not taken at settling.
- **A request the service sends it** is answered by the action whose request line reads it back: the
  method, the path with each argument where `{…}` writes it, each header the line gives, and a body built
  from the arguments as they are. Every argument must be read back. The imitation applies the rule that
  holds, answers what its `expect response` line says, and applies its `afterwards` lines. A request no
  action reads is an `imitation` finding, answered `501`. One that two actions read is a mistake in the
  dependency's specification. One whose arguments the action's `random` definitions cannot draw is an
  `effect` violation: the service used the dependency outside its specification.
- **Values the dependency picks** are `any` in its `expect response` line, and, for a value that is not in
  its response, in the target of an `afterwards` line: `afterwards events[any p where p in event_ids and p
  not in events] becomes …`. The imitation draws each from the `random` definition its condition says it
  is `in`, until the condition holds. Later lines of the rule may use the name.
- **`{ … } or { … }`**, after a rule's `->` or among a rule's lines, are alternative outcomes. The imitation
  draws one, from the test case's choices, so that shrinking tends to the first. Against a real service,
  what it did, its response and its effects, must be one of them, tried in order, and that one's
  `afterwards` lines apply.
- **`<dependency>.<state>`** reads a state of the dependency in rules, `expect` lines and invariants, as it
  is once the step has ended; only the dependency's own actions change it. **`<dependency>.<random>`**
  draws from one of its `random` definitions, as in `sku from inventory.skus`.

### Calls to the dependency

The service's requests to the dependency are effect lines, to the dependency's port:

```text
expect http POST "/v1/payment_intents" to provider.api with
  headers {"Idempotency-Key": any id where id not in deposits, ...},
  body {"amount": amount, "currency": "dkk", "metadata": {"deposit": id}}
answered with status any answer
```

- **Each line matches one call**, under the closed world of effects: a call no line takes is an `effect`
  violation, and so is a line no call matches. A call does not need a VM to be observed: the imitation
  reports it.
- **`answered with <field> <pattern>, …`** checks what the service got back, with the response's own
  fields, `status`, `headers` and `body`, as `expect response` checks what pbt got. A field left out is not
  checked. When the line breaks, `answered` goes on a line of its own at the head's indentation.
- **A name bound earlier on the line** may be used later on it, as a value it must have, such as `id` in
  the body after the header that bound it.
- **A call line outside the rules may bind values**, which the rules may test, as `when answer == 402`: the
  call was answered before the service responded.
- **`do http … to <dependency>.<port>`** sends the imitation a request as another part of the system would,
  such as an operator stocking inventory. It is answered as the action that reads it back says, and is not
  a call of the service.

### What the dependency sends

What a dependency sends the service later, such as a webhook, is an obligation of the call that caused it
([ADR 0052](adr/0052-expect-what-must-happen-later-with-eventually.md)). In the dependency's
specification, an `eventually` line sends it to a URL, with the values it sends:

```text
for each e in [p, f] {
  eventually expect http POST "{webhook_url}" with
    headers {
      "Content-Type": "application/json",
      "Provider-Signature": "t={unix_seconds(now)},v1={hmac_sha256(secret, "{unix_seconds(now)}.{json(events[e])}")}",
    },
    body json(events[e])
}
```

In the service's specification, the same request is expected from the dependency, in the rule that caused
it, with a block for what the service does each time it comes:

```text
eventually expect http POST "/webhooks/provider" to deposits.api from provider with
  body {"type": any type, "data": {"object": {"metadata": {"deposit": id}, ...}}, ...}
-> {
  when deposits[id]["status"] != "pending" -> expect response with status 204
  …
}
```

- **The URL** must be the address of a port of a service, which a setting gives as `{<service>.<port>}`.
  `now` in the line is the time it is sent.
- **When it is sent** is a choice of the test case: at a step boundary after the step that caused it,
  perhaps more than once. The choice is among everything owed so far, and shrinks towards a test case
  without it. A report shows it as a step of its own, with its cause, such as
  `provider: POST /webhooks/provider (from create#1)`. What is never sent in a step is sent, once, when the
  test case settles.
- **The block** is read as an action whose stimulus is the request: `expect response` checks the
  service's answer, effect lines what it does in reaction, `afterwards` lines change the model, and `when`
  rules are tried against the state when it comes. It sees what its action saw, and what its line binds.
  A violation in it is named after its action.
- **The two specifications must agree.** A request the dependency sends that no `eventually … from` line
  expects, and a line for a request it never sent by the time the test case settles, are mistakes in the
  specifications.

Not yet: a rule of the dependency's specification that tests what its own effect lines bound; faults of
the dependency; several ports; protocols other than HTTP.

### Several specifications run together

`pbt run` given several files runs every specification it names live, in one test case
([ADR 0063](adr/0063-run-several-specifications-together.md)):

```sh
pbt run link.pbt legal-entity.pbt core.pbt
```

- **A dependency described by one of them runs live instead of imitated**
  ([ADR 0064](adr/0064-name-a-dependency-s-specification-instead-of-saying-it-is-imitated.md)): the
  service reaches it at the same `{…}`, and the framework carries what it sends there to the live service. Every other dependency is played as
  its block says. A run of one file is a run of that specification alone.
- **Each specification is tested and observed.** Its actions are drawn among the run's. A request another
  live service sends it is read back by its actions, as an imitation reads one: the rule that holds
  applies to its model, and the live service's answer must be what the rule says. A request none of its
  actions reads is the sender's `effect` violation, named after the sender's step.
- **What a specification reads of another**, `<dependency>.<state>` and `<dependency>.<random>`, is the
  other's own, as its actions and the requests it was sent left it.
- **What has one name in production is one thing.** The dependencies of one imitation are one, at one
  address, their queues and buses joined by their names in AWS; one declared differently in two
  specifications is a mistake. The dependencies run from one image at one address are one, and each
  specification's `setup` runs against it, in the order the files are named; two images at one address
  are a mistake.
- **Each specification's names are its own**: two may each have a service `api` or an action `sign_up`. A
  report puts the specification's name, its file's name without `.pbt`, before each action and invariant,
  as `legal-entity: create_person`. A consumer that draws its messages `one of` a state its own actions
  fill takes nothing another live service puts; one that reads them with patterns does
  ([ADR 0062](adr/0062-read-a-delivered-message-and-address-an-imitated-service.md)).

Not yet: a specification only observed, whose actions are not drawn; what an action puts in place of
another service that puts it in production, checked against that service's own specification; for a request another live service sent, its
action's effect lines about files, connections and written-out destinations; delivery between live
services within a step.

## Expressions

| Kind | Forms |
|---|---|
| Values | text `"…"` with `{…}` interpolation; text `"""…"""` without escapes or interpolation, which may span lines and loses the indentation its lines have in common (a first and a last line that are blank are dropped); integers such as `-5`; durations such as `10s`; `true`, `false`, `null`; `empty map`, `empty set`; lists `[a, b]`; objects `{"id": id}`; sizes such as `40MiB`, in the `service` block only |
| Names | arguments, bound values, states, `now`, and names given with `let` (see [Names](#names)) |
| Infrastructure | `sqs.shipments`, `eventbridge.shop`: what a dependency holds of a resource (see [Imitated infrastructure](#imitated-infrastructure)); `dynamodb.table`: an output of a run dependency's setup (see [Infrastructure run from an image](#infrastructure-run-from-an-image)); `provider.replies`: a state of a dependency described by a specification (see [Dependencies described by a specification](#dependencies-described-by-a-specification)) |
| Arithmetic | `a + b`, `a - b`, `-a`, on integers or durations; a time plus or minus a duration is a time, and a time minus a time is a duration; `a * b` on integers, or a duration and an integer in either order, binding more tightly than `+` and `-`; leaving the 64-bit range is a mistake in the specification |
| Comparison | `==`, `!=`, and on integers, durations or times `<`, `<=`, `>`, `>=`; comparisons do not chain |
| Conversion | `seconds(d)`, `unix_seconds(t)` (see [Time](#time)) |
| Text of values | `json(v)`: the compact JSON text of a value; `hmac_sha256(key, text)`: the lowercase hex HMAC-SHA256 of the text's UTF-8 bytes, keyed with the key's (see [Dependencies described by a specification](#dependencies-described-by-a-specification)) |
| Collections | `x[k]` (a map's entry), `o["f"]` (an object's field), `xs[i]` (a list's element, from 0), `k in x`, `k not in x` (a map's key, a set's element, or a list's element equal to `k`), `count(x)` |
| Objects | `{...o, "f": e}`: the fields of `o`, with those written after it replacing fields of the same name |
| Membership | `v in <random>`, `v not in <random>`: whether the definition can draw the value (see [Invalid input](#invalid-input)) |
| List of values | `[<expr> for each k in x]`: the expression's value for each key, element or list element |
| Logic | `and`, `or`, `not` |
| Every element | `all(<condition> for each k in x)`: the condition holds for every key of the map `x`, element of the set `x`, or element of the list `x`; `all` of nothing holds |
| Sum | `sum(<integer> for each k in x)`: the integers added up, one for each key or element |

Every operation on values is a call, `<name>(<argument>, …)`, with positional arguments: `count`,
`seconds`, `unix_seconds`, `sum`, `all`, `json` and `hmac_sha256`. Their names stay free for states, arguments and bound values: a
name followed by `(` is a call.

`<expr> for each k in x if <condition>` counts only the keys or elements for which the condition holds, in
every form above and in a `for each` block: `sum(balances[k] for each k in balances if k != id)`. The form
`<expr> for each k in x` stands only inside `[…]`, `sum(…)` and `all(…)`, whose brackets show what it
covers. The name `k` can be used only there, and must not already be defined.

Over a state, `for each` goes through its keys or elements in the order they entered it, and over a list in
its order.

There are no type annotations: text, integers, durations, times, conditions, maps, sets, lists, objects and
subscriptions are inferred,
and mixing them is an error before anything runs. Values are never converted, except that interpolation
writes an integer in decimal, and `seconds` and `unix_seconds` write a duration or a time as an
integer. Looking up a map entry that does not exist is a mistake in the specification.

## Layout

`pbt fmt` writes two-space indentation, one rule per line or block with the `->` of a run of rules
aligned, a blank line between declarations (consecutive `state`, `random` and `let` lines stay together unless
separated by a blank line), and the `service` entries in a fixed order, with the `platform` block last and
set apart by a blank line. A run dependency's entries follow `run` in the same order, with its `setup`
block last and set apart by a blank line; in a `setup`, its `output` lines come last. In a `dependency` or `platform` block, a resource with settings is set apart from
the line before it by a blank line. A line breaks as formatters break a
call: a list, such as the fields after `with`, an object's fields or a list's elements, is on one line or
has one item on each line.

- A line that fits in 100 characters stays whole. Otherwise its fields go one on each line, indented one
  level below the head, which ends with `with`; a comma follows every field but the last. A value still
  too long breaks in turn, one item on each line, each followed by a comma.
- The head and `within` are not broken; a `"""…"""` document is written as it is.
- `any <name> where <condition>` stays whole on its field's line when that fits. Otherwise `where` and its
  condition go on a line of its own, one level below the field, and if that is still too long, each
  condition it joins with `and` goes on one more line at that level, starting with `and`.
- A rule written on one line after `->` that does not fit becomes a block, `-> { … }`.

```text
expect response with
  status 201,
  body {
    "id": any id where id not in placed,
    "total": any total
      where total == sum(item["quantity"] * item["unit_price"] for each item in order["items"]),
  }
```

A `random` definition that is too long puts each alternative after
the first on a line of its own, starting with `or`, and an object one field on each line.
