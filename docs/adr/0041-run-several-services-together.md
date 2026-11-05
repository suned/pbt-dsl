# 0041. Run several services together

- **Status:** Proposed
- **Date:** 2026-11-05
- **Deciders:** project owner
- **Related:** [0006](0006-layout-of-a-reference-corpus-entry.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0010](0010-package-suts-as-oci-images.md), [0013](0013-run-configuration.md),
  [0017](0017-test-services-that-depend-on-other-services.md), [0019](0019-check-invariants-after-every-action.md),
  [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md), [0030](0030-resources-in-the-dsl.md),
  [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0040](0040-make-the-dsl-s-syntax-consistent.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer), [DSL](../open-questions.md#dsl)

## Context

A microservice architecture is several of a team's own services that call each other. Its bugs are often
in no single service: an order refused at checkout that leaves stock reserved in inventory, a price
changed in inventory that checkout does not see, or a retry from checkout that payments takes as a
second charge. Each service passes a test of its own interface; the system does not.

[ADR 0017](0017-test-services-that-depend-on-other-services.md) (proposed) keeps two ways to test a
service with its dependencies: imitate a dependency from its specification, or run the services together.
It decides the first in detail and leaves the second to "an entry of two of the team's own services that
has at least one bug seen only when they run together", once the VM runner can route between VMs. It
already says what running together means: several services in one specification, each from its own image
and in its own microVM, saved and restored together, observed only through what can be requested.
[ADR 0013](0013-run-configuration.md) left open whether several services are one specification or
several, and [ADR 0040](0040-make-the-dsl-s-syntax-consistent.md) prepared for several by naming the
service on every request line, `to kv_store.api`.

`corpus/shop` is that entry: checkout (Node) takes orders, and for each reserves stock with inventory
(Python) and charges the customer with payments (Python), over HTTP. Its seven bugs are each invisible
from any one service's interface: four are in checkout, one in inventory and two in payments, and each
shows only in a service other than the one the request went to, or in a part of a service that only
another service calls. One needs the network between two services to lose an answer.

What is left to decide is what the specification says, how the services find each other, and what the
framework does with the traffic between them.

## Options considered

1. **Where the services are declared.**
   - (a) One specification for each service, run together by a file or flag that names them. Each stays
     small, but the bugs above are about the system: their rules read one service's state after a
     request to another (stock after an order), and so need one model across the services.
   - (b) **Several `service` blocks in one specification.** One model for the system, and actions that
     act on any service. ADR 0017's choice. Specifications of each service on its own can still exist,
     for imitation.
   - (c) Taken from a Compose file or Kubernetes manifests the project has. Not stated twice, but a
     second format to read, which describes more than a test needs and less than it needs (ports, but not
     the command a variant changes). The open question on topology keeps this.
2. **How the services run.**
   - (a) **One VM for each service.** Each service in its own guest, from its own image, listening on
     whatever port it likes, two of them on the same number. Every connection from one to another leaves
     its VM and passes through the framework on the host, as every outbound connection does already
     (ADR 0007, ADR 0021). There it can be recorded and, later, delayed or broken: the framework is the
     network between them, ADR 0025's first way. A test case restores every VM, in parallel, and needs
     the memory of all of them.
   - (b) One VM for all, each service in a root file system and network namespace of its own inside it.
     One restore per test case and less memory, but the guest agent becomes a container runtime, and
     traffic between services stays inside the guest, out of the framework's reach unless it is routed
     out and back. Worth revisiting if restoring several VMs is too slow, as ADR 0025 does for replicas of
     one image.
3. **How one service finds another.**
   - (a) The specification states the address another service uses, `at "inventory.internal:80"`, as
     `imitate … at` does for a dependency. Fits a name baked into a service, but every service needs one,
     and a fixed number cannot be moved with `--free-ports`.
   - (b) **The framework names it, and the specification refers to it**: `"{inventory.api}"` in another
     service's `command` or `env` stands for the address at which inventory's port `api` is reached,
     as `"{sqs}"` stands for a dependency's (ADR 0038). In a VM the host is the service's name, so a
     Compose-style `http://inventory:8080` written into a service works when the names agree.
4. **The traffic between the services.**
   - (a) Effects, as every outbound request is under ADR 0021's closed world: each action states the calls
     its request makes between services. The specification then fixes how the work is split between
     services, and moving a call from one service to another changes it, though the system behaves the
     same.
   - (b) **Not effects.** The specification describes the system as one (ADR 0025): what a request to it
     answers, what it holds afterwards as seen through any service's requests, and what leaves it (files,
     calls to destinations that are not among its services, messages to infrastructure). Calls between its
     services are how it is built. The framework still records them, and they are the place for faults.
5. **Which service an effect belongs to.**
   - (a) Always named on every effect line, as every request line names its service (ADR 0040). One form,
     but it fixes which service does what, against 4 (b).
   - (b) **Any service, unless the line names one**: `on <service>` for a file, `from <service>` for
     something sent. The two forms say different things (the system wrote this file, or inventory did), so
     they are not two spellings of one. No line written today changes.

## Decision

Options 1 (b), 2 (a), 3 (b), 4 (b) and 5 (b), if accepted. A specification may declare several services.
Each runs in a VM of its own, from its own image; the framework is the network between them, and tells
each where the others are. The traffic between them is not an effect. The specification describes the
system they make up.

### `shop` in the proposed syntax

```text
// A shop of three services that call each other over HTTP (SPEC.md): checkout takes orders, and for each one
// reserves stock with inventory and charges the customer with payments.
service checkout {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "checkout" at "/sut"
  workdir = "/sut"
  command = [
    "node",
    "server.js",
    "--port",
    "{api}",
    "--inventory",
    "http://{inventory.api}",
    "--payments",
    "http://{payments.api}",
  ]
  port api = 8080
}

service inventory {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "inventory" at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
}

service payments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "payments" at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
}

// The units available and the price of each SKU (inventory), the balance of each account (payments), and
// every order placed (checkout).
state stock = empty map
state balances = empty map
state orders = empty map

// Few SKUs and accounts and small numbers, so that orders name SKUs with stock and accounts with money, and
// amounts meet balances. SPEC.md allows larger ones.
random skus = text matching /[A-B]/
random accounts = text matching /[a-b]/
random levels = integer between 0 and 3
random prices = integer between 1 and 3
random money = integer between 0 and 10
random quantities = integer between 1 and 3
random order_ids = one of orders or text matching /ord_[0-9]{1,3}/

action set_stock(sku from skus, quantity from levels, price from prices) {
  do http PUT "/stock/{sku}" to inventory.api with body {"quantity": quantity, "price": price}
  expect response with status 200, body {"sku": sku, "available": quantity, "price": price}
  afterwards stock[sku] becomes {"available": quantity, "price": price}
}

action get_stock(sku from skus) {
  do http GET "/stock/{sku}" to inventory.api
  when sku in stock -> {
    expect response with
      status 200,
      body {"sku": sku, "available": stock[sku]["available"], "price": stock[sku]["price"]}
  }
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

action set_balance(account from accounts, balance from money) {
  do http PUT "/accounts/{account}" to payments.api with body {"balance": balance}
  expect response with status 200, body {"account": account, "balance": balance}
  afterwards balances[account] becomes balance
}

action get_balance(account from accounts) {
  do http GET "/accounts/{account}" to payments.api
  when account in balances -> {
    expect response with status 200, body {"account": account, "balance": balances[account]}
  }
  otherwise                -> expect response with status 404, body {"error": "not_found"}
}

// An order that is refused leaves every service as it was. One that is placed has taken its units from
// inventory and its amount, at the price of the moment, from the account.
action place(account from accounts, sku from skus, quantity from quantities) {
  do http POST "/orders" to checkout.api with body {"account": account, "sku": sku, "quantity": quantity}
  when sku not in stock                                   -> {
    expect response with status 404, body {"error": "unknown_sku"}
  }
  when quantity > stock[sku]["available"]                 -> {
    expect response with status 409, body {"error": "out_of_stock"}
  }
  when account not in balances                            -> {
    expect response with status 404, body {"error": "unknown_account"}
  }
  when quantity * stock[sku]["price"] > balances[account] -> {
    expect response with status 402, body {"error": "insufficient_funds"}
  }
  otherwise                                               -> {
    expect response with
      status 201,
      body {
        "id": any id,
        "account": account,
        "sku": sku,
        "quantity": quantity,
        "amount": quantity * stock[sku]["price"],
        "status": "placed",
      }
    where id not in orders
    afterwards orders[id] becomes {
      "id": id,
      "account": account,
      "sku": sku,
      "quantity": quantity,
      "amount": quantity * stock[sku]["price"],
      "status": "placed",
    }
    afterwards stock[sku]["available"] becomes stock[sku]["available"] - quantity
    afterwards balances[account] becomes balances[account] - quantity * stock[sku]["price"]
  }
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" to checkout.api
  when id in orders -> expect response with status 200, body orders[id]
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

// Checkout releases the stock and refunds the charge every time, and relies on both being idempotent: a
// second cancellation changes nothing.
action cancel(id from order_ids) {
  do http POST "/orders/{id}/cancel" to checkout.api
  when id not in orders                   -> expect response with status 404, body {"error": "not_found"}
  when orders[id]["status"] = "cancelled" -> expect response with status 200, body orders[id]
  otherwise                               -> {
    expect response with
      status 200,
      body {
        "id": id,
        "account": orders[id]["account"],
        "sku": orders[id]["sku"],
        "quantity": orders[id]["quantity"],
        "amount": orders[id]["amount"],
        "status": "cancelled",
      }
    afterwards orders[id]["status"] becomes "cancelled"
    afterwards stock[orders[id]["sku"]]["available"] becomes stock[orders[id]["sku"]]["available"] + orders[id]["quantity"]
    afterwards balances[orders[id]["account"]] becomes balances[orders[id]["account"]] + orders[id]["amount"]
  }
}
```

Nothing in the actions is new: `to inventory.api` and `to payments.api` are ADR 0040's request lines.
What is new is three `service` blocks, `"{inventory.api}"` in checkout's command, and the meaning of the
closed world: none of `place`'s rules has an effect line, though checkout calls inventory in every one,
and payments in the last three. The bugs, and what the framework must draw to find each:

| Bug | In | What the framework draws | What fails |
|---|---|---|---|
| `no-release-on-refusal` | checkout | `set_stock`, `place` for an account that does not exist, `get_stock` | `get_stock`'s response: the units are still taken |
| `stale-price` | checkout | `set_stock`, `place`, `set_stock` with another price, `set_balance`, `place` | the second `place`'s `amount` |
| `charge-unit-price` | checkout | `set_stock`, `set_balance` below the amount, `place` of two units | `place` is answered `201`, not `402` |
| `oversell` | inventory | `set_stock` of one unit, `set_balance`, two `place` | the second `place` is not `409` |
| `exact-balance-declined` | payments | `set_stock`, `set_balance` of exactly the amount, `place` | `place` is answered `402`, not `201` |
| `refund-not-idempotent` | payments | `set_stock`, `set_balance`, `place`, `cancel`, `cancel`, `get_balance` | `get_balance`'s response |
| `retry-new-key` | checkout | (with faults) `set_stock`, `set_balance`, `place`, with the answer to the charge lost after payments applied it | `place` is answered `402`, not `201` |

### How faults will fit

Every connection between two services passes through the framework, so it can do to one what ADR 0017
lets an imitated dependency do to a call: delay it, refuse or reset it, or pass the request on and lose
the answer. The record on faults decides which are drawn; this one only places them. A fault between
services is a choice made for each connection, shrinking towards none, and reported with the services at
either end and the request it carried. `shop`'s specification does not change when faults come: the
retry with the same key makes a lost answer invisible to the system, which is what `retry-new-key` breaks.
Until then the acceptance tests leave that bug out.

### Rules

- **Several `service` blocks.** A specification has one or more. Their names, and those of `dependency`
  blocks, are distinct. Every entry of ADR 0013's block applies to each service separately, including
  `memory_limit` (ADR 0030), so a resource violation names the service.
- **`{<service>.<port>}`** in `command` and `env` stands for the address at which that port of that
  service is reached, `host:port`, from any service, the service itself included. In a VM the host is the
  service's name with each `_` written `-` (`inventory`), which the framework's name service answers, and
  the port is the declared number. Without isolation it is `127.0.0.1` and the port the service listens
  on. `{<port>}` alone, inside a service's own block, still stands for the number it listens on.
- **One VM for each service**, started from its own image together with the others, in parallel. The
  services are ready when every port of every service accepts a connection; they are saved together then
  and restored together before every test case. They are started in no particular order, so a service
  that needs another at start must wait for it, as it must in any deployment.
- **The framework is the network between them.** A connection from one service to another's address
  leaves the first VM and is passed by the host into the second, byte for byte, and recorded with both
  ends. A connection to anything else is an effect, as ADR 0021 says, of whichever service made it.
- **Traffic between the services is not an effect.** No effect line matches it, and none is needed for it.
  A connection to a port of a service that its block does not declare is refused, and is an effect like
  any connection that no line names. Stating some of this traffic when it matters is left to the open
  question on expectations on traffic between services.
- **Effect lines** match an effect of any of the services. `on <service>` after a file line's path narrows
  it to that service's files, `expect file created at "/data/{any name}" on inventory`; `from <service>`
  after the destination of a line for something sent narrows it to what that service sent,
  `expect http POST "/events" to "hooks.test:80" from checkout`, and likewise for `expect connection` and
  an imitation's lines such as `expect sqs send`. A report names the service of every effect.
- **One clock.** Every VM has the same clock, and `do clock advance` moves all of them (ADR 0020). An
  offset for each machine is ADR 0025's, later.
- **When a step ends.** ADR 0038's rule, across every service: the step ends when every imitation has
  nothing left to do, no connection between services is open, and no service has sent anything new for a
  moment. A request that causes calls between services in the background is then judged at its own step.
- **Imitated dependencies are shared.** Every service can reach every `dependency`, `"{sqs}"` stands for
  the same address in each, and an effect line on it may name the service it is `from`.
- **A `protocol` block** applies to the ports of every service, until settings for a port
  ([ADR 0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md), proposed) can differ.
- **`--no-isolation`** runs every service as a host process. Two services that listen on the same number
  then clash, and `pbt run` says to use `--free-ports`, which chooses a port for each port of each service.
  Without a VM, traffic between services is direct, and nothing between them can be recorded or broken.

### The corpus

- An entry with several services has a directory for each, which its `layer` adds, beside one `SPEC.md`,
  `expected.json` and self-check for the whole. This amends ADR 0006's layout.
- **Every service of an entry accepts every variant of the entry**, and a planted bug is a branch in the
  service it belongs to. The acceptance tests append `--variant <name>` to every service's command, as
  ADR 0013 has them do for one. `expected.json` lists the services, and names, for each bug, the service
  it is in.
- The self-check runs the services as host processes, with a proxy between two of them where a bug needs
  the network to lose an answer.

### Out of scope

- Replicas of one service, and routing among them (ADR 0025).
- Infrastructure run beside the services, such as DynamoDB Local (ADR 0025's third way).
- Running a service in one specification and imitating it from its own specification in another, or
  choosing between the two for one run (ADR 0017, [ADR 0031](0031-imitated-dependencies-in-the-dsl.md)).
- Faults between services, as above.
- A service's output in a report, which the open question on logs of the services keeps.

### Order of work

1. Several `service` blocks, `{<service>.<port>}`, and `--no-isolation --free-ports`: `shop` runs as three
   host processes. Every bug but `retry-new-key` is found this way, since `shop` needs neither effects nor
   time.
2. One VM for each service, the host passing connections between them, saved and restored together.
3. `on` and `from` on effect lines, with an entry, or an extension of `shop`, that writes files or calls
   out from more than one service.
4. Faults between services, with the record on faults, and `retry-new-key`.

## Consequences

- A team can specify and test its services together, as they are deployed, with each service's own image
  and no change to its code, and find the bugs that live between them.
- Every test case restores one VM for each service. Restores run in parallel, but a test case costs as
  much memory as all of them, and one slow restore holds up the rest. Shrinking a failure in a system of
  many services is slower than in one.
- Since the framework carries every connection between services, it can later delay, reorder and break
  them as choices that shrink, and report the connection that mattered, which a real network between
  containers could not.
- A specification of the system does not say which service does what, so moving work from one service to
  another does not change it; a reviewer who wants to see the calls between services reads a report, not
  the specification. A rule that must hold of one service's own files or calls says so with `on` or `from`.
- The model spans the services, and grows with each one. A large system may want its specification split
  into a file for each service and a file for the system, which this record does not provide.
- ADR 0013's question of one specification or several for services that interact is answered for running
  them together: one, with several `service` blocks. The open question on topology narrows to replicas,
  infrastructure, importing what a project already describes, and a service with another's address baked
  in under a name that is not that service's block's name.
- New open questions: a service that must be started after another, which of several services
  receives a delivery from a queue they share, and how a specification states something about traffic
  between services when it needs to (a time budget for one hop, a call made once, a header passed on)
  without giving up this record's default.
- If accepted, `docs/language.md` describes several services when the first step is implemented, and ADR
  0006's status line records the amendment to its layout.
