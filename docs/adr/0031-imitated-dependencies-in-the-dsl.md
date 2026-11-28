# 0031. Imitated dependencies in the DSL

- **Status:** Accepted; amended by [0061](0061-imitate-a-service-from-its-real-specification.md), [0062](0062-read-a-delivered-message-and-address-an-imitated-service.md)
- **Date:** 2026-10-30, revised 2026-11-13
- **Deciders:** project owner
- **Related:** [0013](0013-run-configuration.md), [0017](0017-test-services-that-depend-on-other-services.md),
  [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0039](0039-mark-an-action-s-stimulus-with-do.md),
  [0040](0040-make-the-dsl-s-syntax-consistent.md), [0041](0041-run-several-services-together.md),
  [0042](0042-write-a-condition-on-a-matched-value-beside-its-any.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md),
  [0051](0051-interpolate-strings-the-same-way-everywhere.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

[ADR 0017](0017-test-services-that-depend-on-other-services.md) (proposed) decides that a service's
dependencies are imitated from their own specification, and leaves the syntax to a record of its own.
This is that record, for imitation only. Running a team's own services together is
[ADR 0041](0041-run-several-services-together.md)'s.

This record was first proposed before the language had `do` lines, imitated infrastructure and one
consistent syntax. It is revised to fit what was accepted since:

- [ADR 0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md) and
  [ADR 0038](0038-imitated-infrastructure-in-the-dsl.md) imitate infrastructure in a `dependency` block,
  `imitate sqs at …`. Operations that pbt performs, or that deliver something to the service, are `do`
  lines. What the service sends the dependency is effect lines. `<dependency>.<resource>` reads what
  the dependency holds. A step ends when the service is done. An imitation runs on the host, so it needs
  no VM. ADR 0038 already reads a quoted file after `imitate` as this record's specification.
- [ADR 0039](0039-mark-an-action-s-stimulus-with-do.md) gives every action exactly one `do` line. It
  leaves this record's actions without a stimulus (a dependency changing its own state) to be settled
  here.
- [ADR 0040](0040-make-the-dsl-s-syntax-consistent.md) brings in `to`/`from`/`at`,
  `expect response with`, `new` for handles and `any` for matched values, `all(…)` and `for each` blocks,
  calls for operations on values (this record's `json` and `hmac_sha256` among them), and closed headers
  patterns. It also makes every effect line match exactly one effect, where a call and its retries
  after attempts the service saw fail are one. That was designed for this record's calls to a
  dependency, and replaces this record's "matches every call with matching arguments".
- [ADR 0041](0041-run-several-services-together.md) allows several `service` blocks.
  [ADR 0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md) puts a service's ports in a
  `platform` block.
- [ADR 0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md) adds `run "<image>"` as a
  third head of the `dependency` block. A dependency is what the system uses; the line at its head says
  what plays it.
- Faults are left to one record for imitated infrastructure, imitated dependencies, infrastructure run
  from an image and traffic between services (the open question on faults of imitated infrastructure,
  ADR 0041, ADR 0045).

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
2. **what the provider may choose**: an intent's id and each event's, accepting or declining, and whether
   a payment succeeds or fails;
3. **what the provider sends on its own**: each event it has emitted, any number of times, in any order,
   signed with a secret;
4. **what the deposit service sends the provider**, including a header, and what it does with each answer
   it got;
5. **what the deposit service does with each report**, and with a forged one;
6. **conditions on the provider's state** ("at most one intent for each deposit");
7. **what the deposit service sends analytics**, which no response depends on;
8. **how the provider and analytics fail**, which `retry-new-key` and `analytics-blocking` need. That is
   left to the record on faults (below).

`deposits`' provider is a third party. The main use of imitation, though, is a team's own services that
depend on each other: inventory has a specification written to test it, and checkout, which depends on
inventory, imitates inventory from that specification. [`corpus/shop`](../../corpus/shop/SPEC.md), which
ADR 0041 runs together, is the second example (below). For it, a specification must also be able to say:

9. **what other parts of the system do to the dependency**, such as an operator stocking inventory, since
   an imitation starts empty;
10. **how a specification written to test a service is read as its imitation**, including its effect
    lines and its own dependencies, which the imitation does not have;
11. **where the service reaches the dependency**, the same way whether it is imitated or run together.

The syntax follows ADR 0011's aim that a specification reads as a statement of behaviour, and reuses the
shape of an existing line wherever the new thing is the same kind of thing.

## Options considered

1. **Where a dependency's specification lives, and how a service's specification uses it.**
   - (a) In the same file, as a second `service`. Since ADR 0041 that means running it, and a dependency's
     specification is then not shared, which is ADR 0017's reason to imitate from a specification.
   - (b) **A file of its own, named in a `dependency` block**: `imitate "provider.pbt" at
     "provider.test:80"`. A quoted file is a specification and a bare name an imitation (ADR 0038), beside
     `run "<image>"` (ADR 0045). `{provider}` in `command` and `env` stands for where the service reaches
     it, as `{sqs}` does, so a specification with one runs without isolation too. `at "https://…"` serves it
     over TLS, as ADR 0049 does for any imitation.
   - (c) An `import` at the top of the file. Names the file, but has nowhere to say where the service
     reaches it, or to set what the dependency's specification leaves to its user.
2. **What the dependency's specification leaves to its user.** The provider signs webhooks with a secret
   the deposit service is also given, and sends them to a URL the service registered.
   - (a) Fixed in the dependency's specification. Every user would need a copy.
   - (b) **Settings**: the dependency's `service` block declares `setting <name>`, and the user's
     `dependency` block gives each a value with `<name> = <value>`, as it gives an imitation's settings
     (ADR 0038).
3. **What a specification imitated from a file is to the framework.**
   - (a) A mechanism of its own beside ADR 0037's imitations.
   - (b) **An imitation, whose declaration (ADR 0037) is read from the specification**: its operations
     are its actions, the service's calls are observations of them, its states are its readable state,
     its settings are its `setting` lines, and its choice points are the alternatives and the values it
     picks (below). It has no resources, since the specification describes one service. Everything ADR
     0038 says about stepping, idleness, reports and running on the host then holds without a second set
     of rules.
4. **What the dependency may choose.** The provider accepts a payment or declines it, and both are
   correct. A `when` rule cannot choose, since rules depend only on the state and the arguments
   (ADR 0017).
   - (a) A `random` drawn for the purpose, as a hidden argument. It works for an imitation, but when the
     same specification checks the real provider, the argument has no value.
   - (b) **Alternative outcomes: `{ … } or { … }`**, after a rule's `->` and among the lines of a rule's
     block, as `or` separates the alternatives of a `random`. Against a real service the outcome must
     match one of them, and that one's `afterwards` lines apply. An imitation draws one, and shrinks
     towards the first, as a `random` does. This is also the first step of ADR 0027's sets of allowed
     responses, and useful for any service whose answer is not determined.
   - **Values the dependency picks** are `any`, as values the service picks are: in its `expect response`
     line, and, for a value that is not in the response, such as an event's id, in the target of an
     `afterwards` line, `afterwards events[any e where e in event_ids and e not in events] becomes …`. An
     imitation draws a value that meets the condition, so an id is unused and in no order. Against a real
     dependency, the condition is a guarantee it must meet, not a filter on what is drawn.
5. **What the dependency does without being called.** The provider settles a payment later, and sends
   events. ADR 0039 requires a `do` line in every action, so a step that only changes the dependency's own
   state, as this record first proposed, needs a stimulus or another form.
   - (a) **Decide at the call what happens later.** The provider's contract says it emits `processing` at
     once and later `succeeded` or `failed`. Which one is a choice the provider can make when it creates
     the intent, by alternatives. The service sees only the reports, which come when pbt chooses, so
     nothing it can observe changes. No new form, and ADR 0039's rule has no exception. A dependency
     whose later changes depend on what happens in between, such as a broker that fills an order in
     parts as the market moves, does not fit it.
   - (b) A `do` line that names the dependency itself, `do provider succeed(i)`, for a step it takes on
     its own, drawn by the framework between the service's actions. General, but a line whose content
     only repeats the action's name.
   - (c) A request by another party to the dependency's API, such as the customer confirming the
     payment, as `do sqs send` plays another producer. Checkable against a sandbox, but not every
     change a dependency makes has an endpoint that causes it.
   - (d) A declaration of its own beside `action`, for what the dependency does unprompted. Splits the
     syntax by which part of pbt drives a step, which ADR 0038 avoided.
6. **What the dependency sends.** The provider reports events by requests to the service.
   - (a) An action of the dependency's specification whose `do` line is the request it sends,
     `do http POST "{webhook_url}" with …`, drawn as any action, with `one of events` as its argument.
     The request is then apart from the call that caused it, and the service's specification needs an
     action of its own for it (option 7).
   - (b) An `expect` line in an action with no `do` line, as first proposed. ADR 0039 no longer allows
     it.
   - (c) **An obligation of the call that causes it** ([ADR 0052](0052-expect-what-must-happen-later-with-eventually.md)):
     in `create_intent`, `eventually expect http POST "{webhook_url}" with …` for each event. It is an
     effect line, what the provider does as a result of the call, met at a later step. What a dependency
     sends may come more than once, so the delivery contract (each event at least once, in any order) is
     the line itself. When imitated, pbt sends it at a step boundary it chooses,
     and again as it chooses.
   - **Where it sends.** A provider is configured with a webhook URL, and that is what its specification
     states: a setting, `webhook_url`, whose value the user gives as
     `"http://{deposits.api}/webhooks/provider"`, with `{<service>.<port>}` standing for the address of a
     port as it does in `command` (ADR 0041). The line takes the URL whole, in place of a path and `to`.
     This was first proposed as a built-in setting, `client = deposits.api`, naming the port, with a path
     setting beside it and `to client` on the request line. That splits one thing the provider is given
     into two, and needs a built-in name and a special `to`.
7. **How the service's specification states what it does with a report.**
   - (a) An action of its own whose `do` line names the dependency's sending action:
     `do provider.deliver(e)`. Reads as acting on the provider, and hides that the request goes to
     deposits, and so that `expect response` is deposits' answer.
   - (b) The same with the request written as deposits receives it,
     `do http POST "/webhooks/provider" to deposits.api from provider.deliver(e)`. The destination and
     whose response follows are visible, but the report is still apart from the `create` that caused it,
     and its rules dig the deposit out of the event by its path five times.
   - (c) **The provider's obligation, seen from deposits, in the `create` that caused it (ADR 0052)**:
     `eventually expect http POST "/webhooks/provider" to deposits.api from provider with …`, in the rule
     for an accepted intent, followed by a block, `-> { … }`, that states what deposits does each time a
     report comes: its answer, its effects and the change to the model, by rules tried against the state
     then. The block names `id` and `amount` from `create`. It is the line `provider.pbt` writes for the
     same request, seen from the other end, as the line for deposits' call mirrors the provider's
     `create_intent`.
   - (d) The request written out as an action in the service's specification, its body
     `json(provider.events[e])` and its signature computed there. No new construct, but every service
     that uses the provider repeats the signing, and the provider's specification no longer owns its
     delivery format.
8. **The two specifications must agree** (ADR 0052). A report the provider owes that no line of deposits'
   specification expects is a mistake in the specifications: nothing says what deposits does with it. So
   is a line in deposits' specification for a report the provider never owes, found at settling. A forged
   webhook is not something the provider owes: it is an ordinary action of the service's specification,
   with its fields written out.
9. **What the service sends the dependency.**
   - (a) A line naming the dependency's action, with a pattern for each argument:
     `expect provider.create_intent(any id where id not in deposits, amount, id)`. Short, but a reader
     must know the order of the action's arguments, a name written twice means "must be equal", and the
     line does not show that it is a request deposits sends.
   - (b) **The request written out, as ADR 0021's effect lines are, to the dependency's port**:
     `expect http POST "/v1/payment_intents" to provider.api with headers {…}, body {…}`. The line every
     reader already knows, matched against what the service sent, and naming a declared destination
     rather than an address (ADR 0040). The imitation answers the request as the action whose request
     line matches it says: it reads the request back into the action's arguments, applies its rules,
     and gives the response they expect. Like every effect line it matches one call, where a call and
     its retries are one (ADR 0040), so a retry with the same request is the same line and a retry with
     another key is an `effect` violation.
   - **No action matches**: an `imitation` finding, answered `501`, as for any imitation (ADR 0037). The
     specification does not cover what the service did, which is not in itself a bug of the service.
   - **Several actions match**: a mistake in the dependency's specification. `pbt check` reports two
     request lines that can match one request where it can tell, and a run reports a request that two
     actions read back, with the request. Taking the first in the file would hide the mistake.
   - **An action matches, with arguments its domains do not hold**: an `effect` violation, "the service
     used the provider outside its specification".
10. **What the service got back.** The deposit service's response depends on the provider's answer to its
    call, so the specification must be able to read it, and a specification may also want to assert it,
    such as that a service carries on after a webhook of its own got a `500`.
    - (a) The rules read the dependency's state, which records what it answered (`provider.replies`,
      `provider.declined`). No new syntax, but once faults come, the dependency's state no longer says
      what the service saw: a request applied and its answer lost is accepted by the provider and unknown
      to the service.
    - (b) Fields of the effect line, prefixed: `…, body {…}, response_status any answer`. Keeps ADR
      0040's one list after `with`, but every protocol needs a prefixed copy of each response field, and
      what the service sent and what it got are mixed in one list.
    - (c) **A clause after the fields, `answered with <field> <pattern>, …`**, with the response's own
      field names: `… body {…} answered with status any answer`. `expect response` checks what came back
      to pbt; `answered with` checks what came back to the service. No new field names, it works for
      every protocol, and it separates the two directions. For a call that was retried it is the last
      attempt's answer; `status` is `null` when that got none, which only faults cause. On a written-out
      destination it is the framework's `204`.
    - (d) One field whose value is a pattern over the answer, `…, response {"status": any answer}`.
      Reuses object patterns, but treats a response as if it were JSON.
11. **The dependency's state in the service's specification.** `provider.<state>` reads it, in rules,
    `expect` lines and invariants, as it is once the step has ended (ADR 0038): what the dependency did
    during the step is an input to the service, as the arguments are. Only the dependency's own actions
    change it.
12. **Requests to a destination nothing depends on**, analytics.
    - (a) `ignore http at "<host>:<port>"` in a `dependency` block, as first proposed: requests to it are
      answered `204 No Content` and are not effects. Rejected: a `dependency` block declares what plays
      a dependency (an imitation, an image) and how it fails, and an allowance is neither. Where an
      allowance is written, if one is needed, stays with the open question on allowances for effects.
    - (b) **Effect lines** (ADR 0021), as `canvases.pbt` states its analytics: one in each rule that sends.
      No new construct, and the specification checks what the service sends, which `SPEC.md` states.
13. **Computations the provider's protocol needs.** The signature is an HMAC over the exact bytes sent.
    - (a) **Built-in operations, written as calls (ADR 0040)**: `json(v)`, the text of a JSON value,
      compact, with fields in the order written; `hmac_sha256(key, text)`, the lowercase hex
      HMAC-SHA256 of the text's UTF-8 bytes. A body that is `json(v)` is the exact text signed.
    - (b) **Any expression, including text, inside a string's `{…}`**, so that the signed payload can be
      written in the header that carries its signature. Today nothing with a string can stand there.

14. **Acting on the dependency as another part of the system.** An imitated dependency starts from its
    specification's initial state. A team's inventory starts with no stock, so every order is refused and
    the paths worth testing never run.
    - (a) Initial state given in the `dependency` block. A second way to say what the dependency's own
      requests already say, and the open question on data owned by other services.
    - (b) **Request lines to the dependency's port**, `do http PUT "/stock/{sku}" to inventory.api with …`,
      as ADR 0045's `do http … to dynamodb` plays another writer. The imitation answers as the action
      whose request line matches says, and changes its state as that action's `afterwards` lines say.
      `expect response` checks the imitation's answer. Such a request is not an effect of the service.
15. **What of the dependency's specification is used when it is imitated.** A team's specification of its
    own service is written to test it, and has more than its requests and responses.
    - **Request lines, rules, `expect response` lines, `afterwards` lines and invariants** make the
      imitation, as above. Its image and `command` are not used.
    - **Its effect lines are not performed.** They state what the dependency does to its own files and
      dependencies, which the imitation has neither of. Its own `dependency` blocks are not imitated with
      it.
    - **A rule that tests a value bound by one of its effect lines**, such as what its own dependency
      answered with `answered with`, cannot be decided by the imitation. Either (a) `pbt check` reports
      the specification as not imitable, or (b) **the imitation treats each such rule as an alternative**,
      drawn among those whose other conditions hold. (b) keeps a specification usable for both, and is
      what the dependency's contract allows: any answer its own dependency could have caused.
    - **Every request line must read back into its arguments**, so that the imitation can recognise a
      request (ADR 0017). A body built from arguments as they are, `{"sku": sku, "quantity": quantity}`,
      can; one that computes from them, `{"total": price * quantity}`, cannot. `pbt check` reports such an
      action when the specification is imitated.
16. **Where the service reaches a dependency imitated from a team's own specification.**
    - (a) `{<dependency>}`, as for any imitation. Then the service's `command` differs between imitating
      the dependency and running it together with the service (ADR 0041), which writes `{inventory.api}`.
    - (b) **`{<dependency>.<port>}` as well**, for a port of the dependency's specification: the same
      address as `{<dependency>}`, so a `command` written for running the services together also works
      when the dependency is imitated.

## Decision

What the provider sends later, and what the deposit service does with it, are stated as obligations ([ADR 0052](0052-expect-what-must-happen-later-with-eventually.md)), and
this record depends on it.

1b, 2b, 3b, 4b, 5a, 6c, 7c, 8, 9b, 10c, 11, 12b, 13, 14b, 15 with (b) for rules on effect lines' values, and
16b. Faults are left to the record on faults.
This amends ADR 0021's effect lines, which may name a dependency's port and take `answered with`, and
ADR 0040's form of an `expect` line, which gains that clause.

### The provider's specification

```text
// The part of a payment provider's API that deposits uses, and its contract. It is only imitated: there
// is no image to run.
service provider {
  // Where webhooks are sent, and the key that signs them.
  setting webhook_url
  setting secret

  platform server {
    port api = 80
  }
}

// Every intent created, as it was answered; the answer to each idempotency key applied; the keys
// declined; and every event emitted, as it is sent.
state intents = empty map
state replies = empty map
state declined = empty set
state events = empty map

random keys = text matching /[ -~]{1,255}/
random amounts = integer between 1 and 99999999
random deposits = text with length between 1 and 500
random intent_ids = text matching /pi_[A-Za-z0-9]{1,24}/
random event_ids = text matching /evt_[A-Za-z0-9]{1,24}/

action create_intent(key from keys, amount from amounts, deposit from deposits) {
  do http POST "/v1/payment_intents" to provider.api with
    headers {"Idempotency-Key": key},
    body {"amount": amount, "currency": "dkk", "metadata": {"deposit": deposit}}
  // A key already applied gets the first answer again, and creates nothing.
  when key in declined -> {
    expect response with status 402, body {"error": {"type": "card_error", "code": "card_declined"}}
  }
  when key in replies  -> expect response with status 200, body intents[replies[key]]
  // Accepted: the intent is reported processing at once, and later succeeds or fails. Which, the
  // provider decides now (option 5). Or declined.
  otherwise            -> {
    expect response with
      status 200,
      body {
        "id": any id where id in intent_ids and id not in intents,
        "amount": amount,
        "currency": "dkk",
        "status": "processing",
        "metadata": {"deposit": deposit},
      }
    afterwards intents[id] becomes {
      "id": id,
      "amount": amount,
      "currency": "dkk",
      "status": "processing",
      "metadata": {"deposit": deposit},
    }
    afterwards replies[key] becomes id
    afterwards events[any p where p in event_ids and p not in events] becomes {
      "id": p,
      "type": "payment_intent.processing",
      "data": {
        "object": {
          "id": id,
          "amount": amount,
          "currency": "dkk",
          "status": "processing",
          "metadata": {"deposit": deposit},
        },
      },
    }
    {
      afterwards events[any f where f in event_ids and f not in events and f != p] becomes {
        "id": f,
        "type": "payment_intent.succeeded",
        "data": {
          "object": {
            "id": id,
            "amount": amount,
            "currency": "dkk",
            "status": "succeeded",
            "metadata": {"deposit": deposit},
          },
        },
      }
    } or {
      afterwards events[any f where f in event_ids and f not in events and f != p] becomes {
        "id": f,
        "type": "payment_intent.payment_failed",
        "data": {
          "object": {
            "id": id,
            "amount": amount,
            "currency": "dkk",
            "status": "requires_payment_method",
            "metadata": {"deposit": deposit},
          },
        },
      }
    }
    // Each event is sent to the webhook later, perhaps more than once, in any order, signed with the
    // secret (ADR 0052).
    for each e in [p, f] {
      eventually expect http POST "{webhook_url}" with
        headers {
          "Content-Type": "application/json",
          "Provider-Signature": "t={unix_seconds(now)},v1={hmac_sha256(secret, "{unix_seconds(now)}.{json(events[e])}")}",
        },
        body json(events[e])
    }
  } or {
    expect response with status 402, body {"error": {"type": "card_error", "code": "card_declined"}}
    afterwards key in declined
  }
}

```

### `deposits` in the proposed syntax

```text
// Deposits paid through a payment provider, with analytics on the side, which the framework answers
// `204` (ADR 0021).
service deposits {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--provider", "http://{provider}",
             "--provider-secret", "whsec_test", "--analytics", "http://analytics.test"]
  ready_timeout = 10s

  platform server {
    port api = 8080
  }
}

// The payment provider, imitated from the part of its API this service uses.
dependency provider {
  imitate "provider.pbt" at "provider.test:80"
  webhook_url = "http://{deposits.api}/webhooks/provider"
  secret = "whsec_test"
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
  all(
    all(i = j or provider.intents[i]["metadata"] != provider.intents[j]["metadata"] for each j in provider.intents)
      for each i in provider.intents
  )
}

action create(amount from amounts) {
  do http POST "/deposits" to deposits.api with body {"amount": amount}
  // The deposit's id is the idempotency key and the metadata. A failed call is made once more, with the
  // same key, and is the same call; `answer` is what the last attempt got.
  expect http POST "/v1/payment_intents" to provider.api with
    headers {"Idempotency-Key": any id where id not in deposits, ...},
    body {"amount": amount, "currency": "dkk", "metadata": {"deposit": id}}
  answered with status any answer
  when answer = 402           -> {
    expect response with status 201, body {"id": id, "amount": amount, "status": "failed"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "failed"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "failed"}
  }
  // The provider created the intent, whether or not deposits got its answer, which only faults lose.
  when id in provider.replies -> {
    expect response with
      status any status where status = 201 and answer = 200 or status = 202 and answer = null,
      body {"id": id, "amount": amount, "status": "pending"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "pending"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
    // The provider reports on the intent later, perhaps more than once: the first final report settles
    // the deposit, and any other report changes nothing (ADR 0052).
    eventually expect http POST "/webhooks/provider" to deposits.api from provider with
      body {"type": any type, "data": {"object": {"metadata": {"deposit": id}, ...}}, ...}
    -> {
      when deposits[id]["status"] != "pending"    -> expect response with status 204
      when type = "payment_intent.succeeded"      -> {
        expect response with status 204
        expect http POST "/capture" to "analytics.test:80" with
          body {"event": "deposit_succeeded", "properties": {"amount": amount}}
        afterwards deposits[id]["status"] becomes "succeeded"
        afterwards balance becomes balance + amount
      }
      when type = "payment_intent.payment_failed" -> {
        expect response with status 204
        afterwards deposits[id]["status"] becomes "failed"
      }
      otherwise                                   -> expect response with status 204
    }
  }
  // Both attempts failed, which only faults cause, and the provider created nothing.
  otherwise                   -> {
    expect response with status 202, body {"id": id, "amount": amount, "status": "pending"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "pending"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
  }
}

action create_invalid(body from invalid bodies) {
  do http POST "/deposits" to deposits.api with body body
  expect response with status 400, body {"error": "invalid_amount"}
}

// A webhook not signed with the secret is refused, whatever it says. A drawn signature is the right one
// with a probability of 2^-256.
action forged(event from forged_events, signature from signatures) {
  do http POST "/webhooks/provider" to deposits.api with
    headers {"Provider-Signature": signature},
    body event
  expect response with status 400, body {"error": "invalid_signature"}
}

action get(id from ids) {
  do http GET "/deposits/{id}" to deposits.api
  when id in deposits -> expect response with status 200, body {...deposits[id], "id": id}
  otherwise           -> expect response with status 404, body {"error": "not_found"}
}

action balance() {
  do http GET "/balance" to deposits.api
  expect response with status 200, body {"balance": balance}
}
```

How each bug is found without faults:

| Bug | What the framework draws | What fails |
|---|---|---|
| `duplicate-credit` | `create`, accepted; the succeeded report, twice; `balance` | `balance`'s response |
| `late-processing` | `create`; the succeeded report, then the processing one; `get` | `get`'s response |
| `unsigned-accepted` | `forged` | its response |
| `declined-as-paid` | `create`, with the provider's last alternative | `create`'s response |
| `ordered-event-ids` | `create`; the processing report, then the succeeded one, whose id the provider picked to sort before it; `get` | `get`'s response |

### How faults will fit

Faults are left to the record on faults, but the specifications above are written so that they do not
change when faults come, as ADR 0038's are. Faults only add choices, and the same text then finds the two
bugs left:

| Bug | With faults | What fails |
|---|---|---|
| `retry-new-key` | `create`, with the first call applied and its answer lost | the retry, with another key, is a second call that no line matches: `effect` |
| `analytics-blocking` | `create`, with a call to analytics refused | `create`'s response |

What that record must still decide for this record's dependencies: where a dependency's specification
states the error answers its contract allows, such as the provider's `500`, `503` and `429` with their
body (this record first proposed `fault <outcome>` lines outside any action); whether a fault comes
before or after the call is applied; and the faults of a written-out destination, which the framework
answers itself.

### A team's own services: `shop`, imitated

The main use of imitation is a team's own services that depend on each other. Each has a specification
written to test it, and a service that depends on another imitates it from that specification. In
[`corpus/shop`](../../corpus/shop/SPEC.md), checkout reserves stock with inventory and charges with
payments. ADR 0041 runs the three together; here inventory and payments are specified on their own, and
checkout is tested against imitations of them.

Inventory's specification is an ordinary one, written to test inventory:

```text
// inventory/inventory.pbt
service inventory {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

// The units available and the price of each SKU, and each order's reservation while it is held.
state stock = empty map
state held = empty map

random skus = text matching /[A-Za-z0-9_-]{1,32}/
random levels = integer between 0 and 1000000
random prices = integer between 1 and 100000
random quantities = integer between 1 and 100
random orders = text with length between 1 and 64

action set_stock(sku from skus, quantity from levels, price from prices) {
  do http PUT "/stock/{sku}" to inventory.api with body {"quantity": quantity, "price": price}
  expect response with status 200, body {"sku": sku, "available": quantity, "price": price}
  afterwards stock[sku] becomes {"available": quantity, "price": price}
}

action get_stock(sku from skus) {
  do http GET "/stock/{sku}" to inventory.api
  when sku in stock -> expect response with status 200, body {...stock[sku], "sku": sku}
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

action reserve(order from orders, sku from skus, quantity from quantities) {
  do http POST "/reservations" to inventory.api with body {"order": order, "sku": sku, "quantity": quantity}
  when sku not in stock                   -> expect response with status 404, body {"error": "not_found"}
  when quantity > stock[sku]["available"] -> {
    expect response with status 409, body {"error": "out_of_stock"}
  }
  otherwise                               -> {
    expect response with status 201, body {"order": order, "sku": sku, "quantity": quantity}
    afterwards stock[sku]["available"] becomes stock[sku]["available"] - quantity
    afterwards held[order] becomes {"sku": sku, "quantity": quantity}
  }
}

action release(order from orders) {
  do http DELETE "/reservations/{order}" to inventory.api
  when order in held -> {
    expect response with status 204
    afterwards stock[held[order]["sku"]]["available"] becomes
      stock[held[order]["sku"]]["available"] + held[order]["quantity"]
    afterwards order not in held
  }
  otherwise          -> expect response with status 204
}
```

Checkout's specification imitates it, and payments likewise, whose specification is not shown:

```text
// checkout/checkout.pbt
service checkout {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}", "--inventory", "http://{inventory.api}",
             "--payments", "http://{payments.api}"]

  platform server {
    port api = 8080
  }
}

// Inventory and payments, imitated from the specifications their own tests use.
dependency inventory {
  imitate "../inventory/inventory.pbt" at "inventory:8080"
}

dependency payments {
  imitate "../payments/payments.pbt" at "payments:8080"
}

// Every order placed, by id.
state orders = empty map

// An operator stocks inventory, through its public request; the imitation answers and keeps the stock.
action stock(sku from inventory.skus, quantity from inventory.levels, price from inventory.prices) {
  do http PUT "/stock/{sku}" to inventory.api with body {"quantity": quantity, "price": price}
  expect response with status 200
}

action place(account from payments.accounts, sku from inventory.skus, quantity from inventory.quantities) {
  do http POST "/orders" to checkout.api with body {"account": account, "sku": sku, "quantity": quantity}
  expect http GET "/stock/{sku}" to inventory.api answered with status any found
  when found = 404 -> {
    expect response with status 404, body {"error": "unknown_sku"}
  }
  // Inventory refuses the reservation, and nothing is charged.
  otherwise        -> {
    expect http POST "/reservations" to inventory.api with
      body {"order": any id where id not in orders, "sku": sku, "quantity": quantity}
    answered with status 409
    expect response with status 409, body {"error": "out_of_stock"}
  } or {
    // Reserved, and charged at the price inventory gave.
    expect http POST "/reservations" to inventory.api with
      body {"order": any id where id not in orders, "sku": sku, "quantity": quantity}
    answered with status 201
    expect http POST "/charges" to payments.api with
      headers {"Idempotency-Key": id, ...},
      body {"order": id, "account": account, "amount": quantity * inventory.stock[sku]["price"]}
    answered with status any charged
    …
  }
}
```

When checkout calls `POST /reservations`, the imitation finds inventory's `reserve` action, reads the
request back into `order`, `sku` and `quantity`, applies its rules to the imitation's model, answers
`201` or `409` as they say, and applies its `afterwards` lines. Checkout's specification checks what it
sent, and with `answered with`, which outcome its rules describe. Whether inventory's answers are right is
inventory's own specification's job, tested against inventory.

Two things differ from running the services together (ADR 0041), and are worth knowing when a team does
both:

- **Calls between the services are effects here, and are not there.** Imitated, every call checkout makes
  to inventory is a line of checkout's specification, under ADR 0021's closed world. Run together,
  ADR 0041 makes the traffic between services not an effect, and states the system from outside. The same
  specification therefore cannot be used both ways: one for checkout tested alone says how it uses its
  dependencies, and one for the system says what the system does.
- **Where each bug is found differs.** `shop`'s checkout bugs (`no-release-on-refusal`, `stale-price`,
  `charge-unit-price`, and `retry-new-key` with faults) are found by checkout's specification against the
  imitations: a release it does not send, or a charge with the wrong amount, is an `effect` violation at
  the line for the call. Inventory's and payments' bugs (`oversell`, `exact-balance-declined`,
  `refund-not-idempotent`) are found by their own specifications, tested against them. What only running
  them together finds is what no specification describes: a service that does not do what its own
  specification says in a way its tests miss, or behaviour between them that neither states.

### Rules

- **`dependency <name> { imitate "<file>" at "<address>" … }`** imitates the specification in the file,
  relative to this one. Its other lines give a value to each `setting` the specification declares,
  `<setting> = <value>`. A string there may use `{<service>.<port>}`, as in `command`. `pbt check`
  reports a setting that the specification does not declare, and one it declares that has no value. The
  dependency is an imitation (ADR 0037), reached as one is: on the host, over TLS at an `https://`
  address, and at `{<dependency>}` in `command` and `env`, or `{<dependency>.<port>}` for a port of its
  specification, which stands for the same address.
- **A dependency's specification** is an ordinary specification with one `service` block. One without an
  `image` can only be imitated; one with an image, such as a team's own service, is also tested on its
  own, and its image and `command` are not used when it is imitated. Its `service` block declares
  `setting <name>` for each value its user gives, read by name in its actions.
- **What is imitated.** The imitation is made of the specification's request lines, rules,
  `expect response` lines, `afterwards` lines and invariants. Its effect lines are not performed, and its
  own `dependency` blocks are not imitated with it. A rule whose condition tests a value bound by one of
  its effect lines is an alternative the imitation may draw, among the rules whose other conditions hold.
  `pbt check` reports a request line that cannot be read back into its action's arguments, such as one
  whose body computes from them.
- **`<dependency>.<name>`** names a dependency's state, `random` or action in the user's specification. A
  state is read as it is once the step has ended. Only the dependency's own actions change it.
- **`{ … } or { … }`**, after a rule's `->` or among a block's lines, is alternative outcomes. An imitation
  draws one, shrinking towards the first, and the report names it on the step's line. Against a real
  service, what it did, its response and its effects, must match one of them, and that one's
  `afterwards` lines apply.
- **`any <name> [where …]` in the target of an `afterwards` line**, in a dependency's specification only: a
  value the dependency picks that is not in its response. The imitation draws one that meets the
  condition. Later lines of the rule may use the name, as they may a name the response bound.
- **`eventually expect http <METHOD> "<URL>" [with …]`**, in a dependency's specification: a request the
  dependency owes, after the step, to an absolute URL in place of a path and `to` (ADR 0052). The URL
  must be the address of a port of a service of the user's specification, which a run checks once its
  settings are known. When imitated, pbt sends it at a step boundary it chooses, and again as it
  chooses.
- **`eventually expect http <METHOD> "<path>" to <service>.<port> from <dependency> [with …] [-> { … }]`**,
  in the user's specification: the same request, owed by the dependency, seen from the
  service that receives it (ADR 0052). Its block states what the service does each time it comes, with
  `expect response` for the service's answer. `pbt check` reports a line whose head or destination no
  obligation of the dependency's specification can send, and a run reports an obligation that no line
  of the user's specification expects.
- **`do <protocol> <head> to <dependency>.<port> [with …]`**, in the user's specification, sends the
  imitation a request as another part of the system would, such as an operator setting stock. The
  imitation answers as the action whose request line matches says, and applies its `afterwards` lines;
  `expect response` checks that answer. It is not an effect of the service.
- **`expect http <METHOD> "<path>" to <dependency>.<port> [within …] [with …]`** is an effect line for a
  request the service sent to a dependency imitated from a specification, written as ADR 0021's lines
  are, with the port of the dependency's specification in place of an address. It matches one call,
  where a call and its retries are one (ADR 0040), from any service, or from one named with
  `from <service>` (ADR 0041). The imitation answers the request as the action whose request line
  matches it says. A request that no action matches is an `imitation` finding, answered `501`; one that
  two actions match is a mistake in the dependency's specification; one whose arguments the matching
  action's domains do not hold is an `effect` violation.
- **`answered with <field> <pattern>, …`**, after the fields of an effect line for a request the service
  sent, checks the answer the service got, with the protocol's response fields, as `expect response`
  checks the answer pbt got: for HTTP, `status`, `headers` and `body`. For a call that was retried it is
  the last attempt's answer, and `status` is `null` when that got none. A field left out is not checked.
  Every `expect` line is then `expect <head> [within <duration>] [with <field> <value>, …] [answered with
  <field> <pattern>, …] [where <condition>]`. When the line breaks, `pbt fmt` puts `answered` on a line of
  its own at the head's indentation.
- **A name bound with `any` may be used again later on its line**, as a value the line must have:
  `"metadata": {"deposit": id}` after `"Idempotency-Key": any id`.
- **An effect line to a dependency, outside the rules, may bind values**, and the rules may test what it
  bound: the service's response depends on what the dependency answered, which is known before the
  response is checked.
- **`json(v)`, `hmac_sha256(key, text)`**, and any expression, including text, inside a string's `{…}`.

### Out of scope

- Faults (above).
- Allowing requests to a destination without stating them (the open question on allowances for effects).
- Choosing, for one run, between imitating a dependency from its specification and running it as a
  service (ADR 0017, ADR 0041).
- Checking a dependency's specification against the real dependency or a sandbox. Its actions that send
  requests and its alternatives with only `afterwards` lines are then observed, not done, which needs
  ADR 0027's nondeterministic checking.
- A step a dependency takes on its own that cannot be decided at a call (option 5): a broker's fills,
  a subscription that renews with time.
- Bounding the number of calls the service makes, such as at most two attempts.
- Protocols other than HTTP for a dependency's requests, and streams on an open connection (ADR 0026).
- One specification that both tests a service with its dependencies imitated and tests the system run
  together: their calls between services are effects in one and not in the other (above).
- A specification imitated by two dependencies, and a dependency with several ports.

## Consequences

- The provider's specification is written once and is reviewable on its own; every service that uses the
  provider shares it, and states only what it sends and what it does with the answers and the reports.
- A dependency imitated from a specification is used with lines a reader already knows: a `dependency`
  block, effect lines for what the service sends it, `eventually expect … from <dependency>` in the action
  that caused what the dependency sends later (ADR 0052), and `<dependency>.<name>` for what it holds. It
  needs no VM, and the language gains no second set of rules for it. `deposits` still needs a VM, for
  its analytics' effect lines.
- Every action has its `do` line, as ADR 0039 requires. What the provider does later is an obligation of
  the call that caused it, stated beside it, and reported as a step with its cause; the chain each of
  `deposits`' bugs is about reads in `create`.
- A team can test each of its services alone against the specifications of the services it depends on,
  which their own tests keep honest, and change one service without running the others. A
  specification written to test a service is also its imitation, as long as its request lines read back
  into their arguments, which favours requests built directly from arguments.
- A service imitated from its specification answers only as its specification says, so behaviour no
  specification describes, and a service that differs from its specification in ways its own tests miss,
  are found only by running the services together (ADR 0041).
- Deciding at creation whether a payment succeeds costs nothing observable for `deposits`, but does not
  carry over to dependencies whose later changes depend on time or on each other. The first such
  dependency reopens option 5.
- Three constructs are useful beyond dependencies: alternative outcomes, which are also ADR 0027's first
  step; `answered with`, which can state what any request the service sends must be answered, such as
  a webhook to a third party that got a `500`; and the two functions.
- A call to a dependency reads as any other request the service sends, and the provider's request form
  is written twice, in its specification and in each line that expects the call. The two are checked
  against each other at every call.
- Without a way to name a value (an open question), the intent is written out four times in
  `create_intent`, and the secret twice, in `command` and in the `dependency` block. Stating a report in
  the `create` that caused it removes the worst case, the deposit dug out of an event five times.
- `retry-new-key` is reported as an `effect` violation, at the line for the call, before the invariant
  would see it. The corpus manifest records `invariant`, and changes when the specification is written.
- The checker gains checks: two actions of a dependency's specification whose request lines can match
  one request, a line `from` a dependency that no obligation of its specification can send, a setting
  without a value, `any` in an `afterwards` line's target outside a dependency's specification, a
  request to a URL outside one, and, for each action of a dependency's specification, that its request
  can be read back into its arguments (ADR 0017).
- The open questions on answers to the service's requests and on functions for providers'
  protocols are settled for HTTP, and ADR 0017 can be accepted with it. New open question: a step a
  dependency takes on its own.
