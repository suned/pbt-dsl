# 0031. Imitated dependencies in the DSL

- **Status:** Proposed
- **Date:** 2026-10-30
- **Deciders:** project owner
- **Related:** [0012](0012-syntax-of-the-dsl-version-1.md), [0013](0013-run-configuration.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [0017](0017-test-services-that-depend-on-other-services.md),
  [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md), [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md),
  [0028](0028-generate-structured-and-invalid-input.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

[ADR 0017](0017-test-services-that-depend-on-other-services.md) (proposed) decides that a service's
dependencies are imitated from their own specification, and leaves the syntax to a record of its own.
This is that record, for imitation only; running services together gets its own later.

The corpus entry [`deposits`](../../corpus/deposits/SPEC.md) is the worked example. A deposit service asks
a payment provider for a payment intent, learns the outcome later from signed webhooks, and sends
analytics on the side. Its seven bugs all pass the happy path:

- `duplicate-credit`: a webhook delivered twice credits the deposit twice;
- `late-processing`: a `processing` event after the final one moves the deposit back to `pending`;
- `unsigned-accepted`: a forged webhook is accepted;
- `retry-new-key`: the retry after a lost answer uses a new idempotency key, and the provider charges
  twice;
- `declined-as-paid`: a `402` is taken as a payment;
- `ordered-event-ids`: events whose id sorts before the last one applied are dropped as stale;
- `analytics-blocking`: a deposit fails while analytics is down.

To find them, a specification must be able to say:

1. **what the provider is**: its requests and responses, its state, and its contract, written once, apart
   from the deposit service's specification, so that every service that uses it shares it;
2. **what the provider may choose**: an intent's id, accepting or declining, and when to succeed or fail
   a payment;
3. **what the provider does on its own**: emit events and deliver each one any number of times, in any
   order, signed with a secret;
4. **how the provider fails**: no answer, a closed connection, an error status, before or after it applied
   the request;
5. **what the deposit service sends the provider**, including a header, and what it does with each answer
   it got;
6. **what the deposit service does with each delivery**, and with a forged one;
7. **conditions on the provider's state** ("at most one intent for each deposit");
8. **a destination that is only allowed**, analytics, which may also fail.

The syntax follows ADR 0011's aim that a specification reads as a statement of behaviour, and reuses the
shape of an existing line wherever the new thing is the same kind of thing.

## Options considered

1. **Where a dependency's specification lives, and how a service's specification uses it.**
   - (a) In the same file, as a second `service`. Short for one use, but the dependency's specification is
     then not shared, which is ADR 0017's reason to imitate from a specification.
   - (b) **A file of its own, named in a `dependency` block** of the service's specification. The block
     is shaped like the `service` block (ADR 0013): a name, then entries. `imitate "provider.pbt" on
     "provider.test:80"` names the file and the destination the service reaches it at, as `layer "." at
     "/sut"` names a directory and where it goes, and with `on "<host>:<port>"` as in a request line and
     an effect line (ADR 0021). Running a dependency instead of imitating it would later be `run`, in
     the same place.
   - (c) An `import` at the top of the file. Names the file, but has nowhere to say where the service
     reaches it, or to set what the dependency's specification leaves to its user.
2. **What the dependency's specification leaves to its user.** The provider signs webhooks with a secret
   the deposit service is also given, and sends them to a path the service chose.
   - (a) Fixed in the dependency's specification. Every user would need a copy.
   - (b) **Settings**: the dependency's `service` block declares `setting <name>`, and the user's
     `dependency` block gives each a value with `<name> = <value>`, as the `service` block gives
     `workdir`. One built-in setting, `client`, names the port of the user's service that the dependency
     sends its own requests to.
3. **What the dependency may choose.** The provider accepts a payment or declines it, and both are
   correct. A `when` rule cannot choose, since rules depend only on the state and the arguments
   (ADR 0017).
   - (a) A `random` drawn for the purpose, as a hidden argument. It works for an imitation, but when the
     same specification checks the real provider, the argument has no value.
   - (b) **Alternative outcomes of one rule: `-> { … } or { … }`**, as `or` separates the alternatives of a
     `random`. Against a real service the response must match one of them, and that one's `afterwards`
     lines apply; an imitation draws one, and shrinks towards the first, as a `random` does. Values the
     dependency picks are `any` in its `expect` line, as today: an imitation draws one that meets the
     `where`, so the intent's id is drawn, not the next in order. This is also the first step of
     ADR 0027's sets of allowed responses, and useful for any service whose answer is not determined.
4. **What the dependency does on its own.**
   - (a) **Changes to its own state**: an action with no request and no `expect`, as an action that
     moves `now` changes the environment (ADR 0020). In a dependency's specification it may change any
     state. The provider emits events this way. An imitation draws these actions between the service's
     actions, and shrinking removes them as it removes any.
     - **Values it picks** are written `any <name>` on an `afterwards` line, with `where`, as a response
       binds a value the service picks: `afterwards events[any e] becomes {…} where e in event_ids and e
       not in events`. An imitation draws a value that meets the `where`, so an event's id is unused and
       in no order. Against a real dependency, the `where` is a guarantee the dependency must meet, not a
       filter on what is drawn.
     - **Conditions on the arguments** (`action processing(…) where …`, chosen only with arguments that
       meet it) were considered and are rejected. On an action with a request, such a precondition would
       let a specification leave out what the service does with a request a client may well send (an
       overdraft, an unknown id), and the framework would never send it; the language instead makes the
       rules state a response for every input. A dependency's own actions need none: which intents can be
       reported is a state the model keeps (`unreported`, as `unsettled`), and an unused id is a value the
       dependency picks.
   - (b) **Requests it sends**: an action with no request whose line is ADR 0021's
     `expect http <METHOD> "<path>" on client …`, the line that already states a request a service sends.
     The provider delivers events this way. Against a real provider, it is what the provider must do;
     for an imitation, the framework sends it.
   - The delivery contract is then the dependency's model: an action that delivers `one of events`, and
     never removes the event, may deliver any event emitted, any number of times, in any order. A FIFO
     contract would be a model that delivers only the oldest. No delivery construct is needed.
5. **What the service does with what the dependency sends.** The deposit service's response to a webhook,
   and how its model changes, belong to the deposit service's specification.
   - (a) The framework draws the dependency's sending actions by itself, and the service's specification
     has a handler for each. A second kind of declaration beside `action`.
   - (b) **An action whose request is the dependency's**: `request provider.deliver(e)`, in place of
     `request http …`, with its rules and `afterwards` lines as in any action. The action is drawn as any
     action is, from arguments drawn from the dependency's state (`e from one of provider.events`), and
     the request is the one the dependency's action sends. The checker reports a dependency's sending
     action that no action of the service's specification uses, so a delivery cannot be forgotten.
   - A forged delivery is not something the dependency does. It is an ordinary action of the service's
     specification, with a request line written out.
6. **What the service sends the dependency, and what it got.** Under ADR 0021's closed world, every
   request the service sends must be expected.
   - (a) `expect http POST "/v1/payment_intents" on "provider.test:80" with …`, as for a webhook today.
     It repeats the request's form, which the dependency's specification already states, and says
     nothing of the answer.
   - (b) **`expect provider.create_intent(<patterns>)`**: the dependency's action, with a pattern for each
     argument, as an effect line. It matches every call the service made of that action with matching
     arguments, so a retry with the same arguments is the same line, and a retry with others is an
     `effect` violation. `any` binds an argument, as in a response. The line takes one field,
     **`status`**, the status of the last answer the service got, which is `null` when that call got no
     answer. Unlike other effect lines, a dependency line above the rules may bind values, and the rules
     may test them: the service's response depends on what the dependency answered, which is known
     before the response is checked.
   - A request the service sends that matches no action of the dependency's specification, or whose
     arguments the specification would never draw, is an `effect` violation: "the service used the
     provider outside its specification".
7. **The dependency's state in the service's specification.** `provider.<state>` reads it, in rules,
   invariants and `afterwards` lines, and `provider.<random>` and `provider.<action>` name its
   definitions. It cannot be set: only the dependency's own actions change it. In an action of the
   service's specification, the dependency's state is read as it is **once the response has arrived**:
   what the dependency did during the request is an input to the service, as the arguments are. The
   service's own state is read before the action, as always.
8. **Faults.**
   - (a) In the user's `dependency` block. Every user restates what the provider may do.
   - (b) **In the dependency's specification, outside any action: `fault <outcome>`**, one line each, as an
     `expect` line outside any action applies to every response. `fault no answer`, `fault closed`, and
     `fault status 500 or 503 or 429, body {…}`, whose fields are a response's. Any call to the
     dependency may get any of them, before or after the call is applied; that, and which fault, is a
     choice each call, shrinking towards none. A dependency without a specification (option 10) states
     its faults in its `dependency` block, in the same form.
9. **Headers.** The provider's idempotency key and the webhook's signature are headers, which the
   language cannot write.
   - (a) **A `headers` field**, in a request line after `with` and in an `expect` line, before `body`:
     `with headers {"Idempotency-Key": key}, body {…}`, `expect status 200, headers {…}`. Header names
     are case-insensitive. A headers pattern lists headers that must be present with those values, and
     allows any others, unlike a JSON object, since every HTTP client adds headers of its own.
10. **A destination that is only allowed.**
    - (a) **`ignore http on "<host>:<port>"` in a `dependency` block**: requests to it are answered
      `204 No Content` and are not effects, with any `fault` lines in the same block. No line can expect
      a request to it.
11. **Computations the provider's protocol needs.** The signature is an HMAC over the exact bytes sent.
    - (a) **Built-in functions**: `json(v)`, the text of a JSON value, compact, with fields in the order
      written; `hmac_sha256(key, text)`, the lowercase hex HMAC-SHA256 of the text's UTF-8 bytes. A body
      that is `json(v)` is the exact text signed. Others are added as protocols need them.

## Decision

1b, 2b, 3b, 4a and 4b, 5b, 6b, 7, 8b, 9a, 10a, 11a, if accepted.

### The provider's specification

```text
// The part of a payment provider's API that deposits uses, and its contract. It is only imitated: there
// is no image to run.
service provider {
  port api = 80
  // The key that signs webhooks, and the path of the client's port they are sent to.
  setting secret
  setting webhook_path
}

// Every intent created, as it was answered; the answer to each idempotency key applied; every event
// emitted, as it is sent; the intents not yet reported processing; and those that have not yet
// succeeded or failed.
state intents = empty map
state replies = empty map
state declined = empty set
state events = empty map
state unreported = empty set
state unsettled = empty set

random keys = text matching /[ -~]{1,255}/
random amounts = integer between 1 and 99999999
random deposits = text with length between 1 and 500
random intent_ids = text matching /pi_[A-Za-z0-9]{1,24}/
random event_ids = text matching /evt_[A-Za-z0-9]{1,24}/

// Any call may fail, before or after it is applied.
fault no answer
fault closed
fault status 500 or 503 or 429, body {"error": {"type": "api_error", ...}}

action create_intent(key from keys, amount from amounts, deposit from deposits) {
  request http POST "/v1/payment_intents" on api with headers {"Idempotency-Key": key}, body {
    "amount": amount,
    "currency": "dkk",
    "metadata": {"deposit": deposit},
  }
  // A key already applied gets the first answer again, and creates nothing.
  when key in declined -> expect status 402, body {"error": {"type": "card_error", "code": "card_declined"}}
  when key in replies  -> expect status 200, body intents[replies[key]]
  otherwise            -> {
    expect status 200, body {
      "id": any id,
      "amount": amount,
      "currency": "dkk",
      "status": "processing",
      "metadata": {"deposit": deposit},
    }
      where id in intent_ids and id not in intents
    afterwards intents[id] becomes {
      "id": id,
      "amount": amount,
      "currency": "dkk",
      "status": "processing",
      "metadata": {"deposit": deposit},
    }
    afterwards replies[key] becomes id
    afterwards id in unreported
    afterwards id in unsettled
  } or {
    expect status 402, body {"error": {"type": "card_error", "code": "card_declined"}}
    afterwards key in declined
  }
}

// Each intent is reported processing once, and later succeeds or fails, once. The provider picks each
// event's id, unused and in no order.
action processing(i from one of unreported) {
  afterwards events[any e] becomes {"id": e, "type": "payment_intent.processing", "data": {"object": intents[i]}}
    where e in event_ids and e not in events
  afterwards i not in unreported
}

action succeed(i from one of unsettled) {
  afterwards events[any e] becomes {
    "id": e,
    "type": "payment_intent.succeeded",
    "data": {"object": {...intents[i], "status": "succeeded"}},
  }
    where e in event_ids and e not in events
  afterwards i not in unsettled
}

action fail(i from one of unsettled) {
  afterwards events[any e] becomes {
    "id": e,
    "type": "payment_intent.payment_failed",
    "data": {"object": {...intents[i], "status": "requires_payment_method"}},
  }
    where e in event_ids and e not in events
  afterwards i not in unsettled
}

// Every event emitted is delivered at least once, in any order, signed with the secret.
action deliver(e from one of events) {
  expect http POST "{webhook_path}" on client with headers {
    "Content-Type": "application/json",
    "Provider-Signature": "t={now as unix seconds},v1={hmac_sha256(secret, "{now as unix seconds}.{json(events[e])}")}",
  }, body json(events[e])
}
```

### `deposits` in the proposed syntax

```text
// Deposits paid through a payment provider, with analytics on the side.
service deposits {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--provider", "http://provider.test",
             "--provider-secret", "whsec_test", "--analytics", "http://analytics.test"]
  port api = 8080
  ready_timeout = 10s
}

// The payment provider, imitated from the part of its API this service uses.
dependency provider {
  imitate "provider.pbt" on "provider.test:80"
  client = api
  secret = "whsec_test"
  webhook_path = "/webhooks/provider"
}

// Analytics are answered and never checked, and may be down. No response depends on them.
dependency analytics {
  ignore http on "analytics.test:80"
  fault no answer
  fault closed
  fault status 503
}

// Every deposit by id, and the sum of those that succeeded.
state deposits = empty map
state balance = 0

random amounts = integer between 1 and 1000000
random bodies = {"amount": amounts}
random ids = one of deposits or text matching /[a-z0-9_]{1,16}/
random signatures = text matching /t=[0-9]{10},v1=[0-9a-f]{64}/
random forged_events = {
  "id": provider.event_ids,
  "type": "payment_intent.succeeded" or "payment_intent.payment_failed" or "payment_intent.processing",
  "data": {"object": {"metadata": {"deposit": ids}}},
}

// The provider holds at most one intent for each deposit: a retry never charges twice.
invariant one_intent_per_deposit {
  (i = j or provider.intents[i]["metadata"] != provider.intents[j]["metadata"] for each j in provider.intents)
    for each i in provider.intents
}

action create(amount from amounts) {
  request http POST "/deposits" on api with body {"amount": amount}
  // The deposit's id is the idempotency key and the metadata. A failed call is made once more, with the
  // same key; `answer` is what the last call got.
  expect provider.create_intent(any id, amount, id), status any answer where id not in deposits
  when answer = 200 -> {
    expect status 201, body {"id": id, "amount": amount, "status": "pending"}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
  }
  when answer = 402 -> {
    expect status 201, body {"id": id, "amount": amount, "status": "failed"}
    afterwards deposits[id] becomes {"amount": amount, "status": "failed"}
  }
  // Both calls failed: the provider may or may not have created the intent.
  otherwise         -> {
    expect status 202, body {"id": id, "amount": amount, "status": "pending"}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
  }
}

action create_invalid(body from invalid bodies) {
  request http POST "/deposits" on api with body body
  expect status 400, body {"error": "invalid_amount"}
}

// The provider delivers an event it has emitted. Succeeded and failed are final; anything else, and any
// event for a final deposit, changes nothing.
action event(e from one of provider.events) {
  request provider.deliver(e)
  when provider.events[e]["data"]["object"]["metadata"]["deposit"] not in deposits -> expect status 204
  when deposits[provider.events[e]["data"]["object"]["metadata"]["deposit"]]["status"] != "pending" -> {
    expect status 204
  }
  when provider.events[e]["type"] = "payment_intent.succeeded" -> {
    expect status 204
    afterwards deposits[provider.events[e]["data"]["object"]["metadata"]["deposit"]]["status"] becomes "succeeded"
    afterwards balance becomes balance + provider.events[e]["data"]["object"]["amount"]
  }
  when provider.events[e]["type"] = "payment_intent.payment_failed" -> {
    expect status 204
    afterwards deposits[provider.events[e]["data"]["object"]["metadata"]["deposit"]]["status"] becomes "failed"
  }
  otherwise -> expect status 204
}

// A webhook not signed with the secret is refused, whatever it says. A drawn signature is the right one
// with a probability of 2^-256.
action forged(event from forged_events, signature from signatures) {
  request http POST "/webhooks/provider" on api with headers {"Provider-Signature": signature}, body event
  expect status 400, body {"error": "invalid_signature"}
}

action get(id from ids) {
  request http GET "/deposits/{id}" on api
  when id in deposits -> expect status 200, body {...deposits[id], "id": id}
  otherwise           -> expect status 404, body {"error": "not_found"}
}

action balance() {
  request http GET "/balance" on api
  expect status 200, body {"balance": balance}
}
```

How each bug is found:

| Bug | What the framework draws | What fails |
|---|---|---|
| `duplicate-credit` | `create`, `succeed`, `event` twice with the same `e`, `balance` | `balance`'s response |
| `late-processing` | `create`, `processing`, `succeed`, the succeeded `event`, then the processing one, `get` | `get`'s response |
| `unsigned-accepted` | `forged` | its response |
| `retry-new-key` | `create`, with the first call applied and its answer lost | the retry's key matches no line: `effect` |
| `declined-as-paid` | `create`, with the provider's second alternative | `create`'s response |
| `ordered-event-ids` | as `late-processing` in the other order, with the succeeded event's id sorting before the processing one's | `get`'s response |
| `analytics-blocking` | `create`, with an analytics fault | `create`'s response |

### New elements

- **`dependency <name> { … }`**, with `imitate "<file>" on "<host>:<port>"` or `ignore http on
  "<host>:<port>"`, a value for each setting of the dependency's specification, and, for an ignored
  destination, `fault` lines. The service reaches the dependency at that destination however it learned it
  (ADR 0021). A `dependency` is an imitation, so it needs isolation: `pbt run --no-isolation` refuses it
  until ADR 0017's imitation without isolation.
- **A dependency's specification** is an ordinary specification with a `service` block that may lack an
  `image`, in which case it can only be imitated, and that declares `setting <name>` for each value its
  user gives. `client` is a built-in setting: the port of the user's service that the dependency sends to.
- **`<dependency>.<name>`** names a dependency's state, `random` or action in the user's specification.
- **`-> { … } or { … }`**: alternative outcomes of a rule.
- **`any <name>` on an `afterwards` line, with `where`**, in a dependency's own actions: a value the
  dependency picks.
- **An action with no request and only an `expect http … on client` line**: a request the dependency
  sends on its own. **An action with neither**, in a dependency's specification: a change to its state.
- **`request <dependency>.<action>(<args>)`**: an action whose request is one the dependency sends.
- **`expect <dependency>.<action>(<patterns>)[, status <pattern>]`**: calls the service made to a
  dependency, as an effect line; bindings from it may be tested by the rules below it.
- **`fault no answer`, `fault closed`, `fault status <values>[, body <value>]`**.
- **`headers`**, in a request line and an `expect` line.
- **`json(v)`, `hmac_sha256(key, text)`**, and any expression, including text, inside a string's `{…}`.

### Out of scope

- Running a dependency (`run "<file>"`), and checking a dependency's specification against the real
  dependency or a sandbox. An imitation-only specification has actions a tester cannot start (`succeed`)
  and needs ADR 0027's nondeterministic checking to be used that way.
- Bounding the number of calls the service makes, such as at most two attempts; a retry storm passes.
- Protocols other than HTTP for a dependency, and streams on an open connection (ADR 0026).
- Several replicas of the dependency's state, and a dependency shared by several services under test.

## Consequences

- The provider's specification is written once and is reviewable on its own; every service that uses the
  provider shares it, and states only what it sends and what it does with the answers and deliveries.
- The specification of `deposits` grows three constructs that are useful without dependencies: alternative
  outcomes, headers, and the two functions. Alternative outcomes are also
  ADR 0027's first step.
- Without a way to name a value (an open question), the deposit's id inside an event is written out in
  full five times in `event`. This is the strongest case for naming values so far.
- `retry-new-key` is reported as an `effect` violation, at the line for the call, before the invariant
  would see it. The corpus manifest records `invariant`, and changes when the specification is written.
- The dependency's own actions (`processing`, `succeed`, `fail`) are steps of the test case. A minimal
  case in the corpus lists only the service's steps, so the acceptance tests count the service's steps.
- The checker gains checks: a dependency's sending action that no action uses, a setting without a
  value, `any` on an `afterwards` line outside a dependency's own actions, and, for each action of a
  dependency's specification, that its request can be read back into its arguments (ADR 0017).
- The secret is written twice, in `command` and in the `dependency` block, until values can be named.
- If accepted, the open questions on answers to the service's requests and on functions for providers'
  protocols are settled for HTTP, the part of the open question on allowances that concerns requests is
  settled, and ADR 0017 can be accepted with it. New open questions: bounding the number of calls, and
  checking a specification against a sandbox.
