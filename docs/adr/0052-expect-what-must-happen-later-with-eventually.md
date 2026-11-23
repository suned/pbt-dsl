# 0052. Expect what must happen later with eventually

- **Status:** Accepted
- **Date:** 2026-11-17
- **Deciders:** project owner
- **Related:** [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md),
  [0030](0030-resources-in-the-dsl.md), [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0036](0036-check-events-after-their-action-while-later-actions-run.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0039](0039-mark-an-action-s-stimulus-with-do.md),
  [0040](0040-make-the-dsl-s-syntax-consistent.md), [0041](0041-run-several-services-together.md),
  [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md),
  [open questions: rules over the whole run, settled state](../open-questions.md#dsl)

## Context

An action states what follows from one step: its response, its effects and the change to the model, all
checked by the time the step ends. Some consequences of a step come after later steps, and the language has
no way to state them where they are caused:

- **A dependency's webhooks.** In [ADR 0031](0031-imitated-dependencies-in-the-dsl.md)'s `deposits`, a
  payment provider that accepts an intent later reports it processing, then succeeded or failed, each
  report sent to the deposit service at least once, in any order. An earlier draft of ADR 0031 wrote the
  report as an action of its own in the deposit service's specification,
  `do http POST "/webhooks/provider" to deposits.api from provider.deliver(e)`, apart from the `create`
  that caused it. A reader had to rebuild "a deposit is created, the provider reports its outcome, the
  deposit ends final" from three places, though that chain is what every one of its bugs is about.
- **A queue's later deliveries.** In `fulfilment` (ADR 0038), a reserved order's shipments may go out at a
  redelivery rather than at the delivery that reserved it. The open question on rules over the whole run
  says a shipment "cannot be expected at the action that reserved the order".
- **What holds once the system is quiet.** [ADR 0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md)
  (proposed) needs to state what holds once settled, and ADR 0025's deliveries from infrastructure need to
  be made before a test case ends.

The open question on rules over the whole run names this as one of three extensions the language needs:
**obligations**, something that must follow, within a bound or once the system has settled. It notes that
an unbounded obligation can be checked only at a point where the run has settled, and that the forms should
stay few.

`within <duration>` is not this. It bounds how fast the service does what its step caused, in real time
([ADR 0030](0030-resources-in-the-dsl.md)), and
[ADR 0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md) (proposed) makes every step
wait until the bounds of its effect lines have passed, so that everything that arrives in a step was caused
by it. An obligation is about order, not speed: something owed after later steps have happened.

A specification must be able to say:

1. **that something must happen after a step, possibly after later steps**: the provider sends each report;
2. **who owes it**: in the provider's specification, the provider; in the deposit service's, also the
   provider, while the deposit service owes the answer and what follows;
3. **that it may happen more than once**, and what the receiver must do each time, with the state as it is
   then: a duplicate report changes nothing.

## Options considered

1. **Where an obligation is written.**
   - (a) As an action of its own, as ADR 0031's draft did. Detached from its cause, as above.
   - (b) As an `invariant` with a temporal form, "after a deposit is created, eventually …". The cause is
     then restated as a pattern over the history, and the obligation's values (the deposit's id, its
     amount) must be found again rather than named where they were bound.
   - (c) **An `expect` line in the action that causes it**, among the rule's other lines, using the names
     the action bound, marked as owed later.
2. **How a line says that it is owed later.**
   - (a) `within` alone, given a second job: by this time after the step began, whether or not later
     steps happen in between, measured on the service's clock so that `within 3d` and `within 50ms` are
     one notion. A draft of this record decided that. It made one simple concept complicated: whether a
     line held its step came to depend on where the names it bound were used, the clock `within` is
     measured on had to change for every line, and speed and obligation, which answer different
     questions, shared a word. ADR 0036's windows looked like a precedent, but were only a way of
     checking a speed bound without waiting, which ADR 0053 withdraws.
   - (b) **A word of its own, `eventually`, for order**: what the line matches may come after later steps,
     and must have come by the time the test case has settled. `within` keeps one job, speed, and an
     `eventually` line has none.
3. **What `eventually` is attached to.**
   - (a) A condition, `eventually <condition>`. A condition on the model is the specification's own, and
     checks nothing about the service.
   - (b) **An `expect` line**, as every other statement of what the system does.
4. **The webhook in the deposit service's specification: `do` or `expect`.**
   - (a) `eventually do http POST … to deposits.api from provider`: pbt sends it on the provider's behalf,
     so `do`. That follows the framework's division of work, not the reader's model, in which the
     provider sends it.
   - (b) **`eventually expect http POST "/webhooks/provider" to deposits.api from provider with …`**: an
     expectation that the provider sends deposits this request. It is the line `provider.pbt` writes for
     the same request, seen from the other end, and mirrors the line for the call deposits makes, `expect
     http POST "/v1/payment_intents" to provider.api with … answered with …`. `do` stays for what pbt
     itself does as a client of the system. `from <service>` already names who sent what an effect line
     matches (ADR 0041).
5. **Who owes what an `eventually` line expects.** The party that sends what the line matches: the
   specification's service for a line without `from`, and the named dependency for a line `from` one.
   Since the line asserts that the request comes, it stands where that is true: in the deposit service's
   specification, in the rule for an intent the provider created, not for one it declined.
6. **How many times.**
   - (a) Exactly once, as every effect line (ADR 0040). Wrong for a provider that sends a report again
     after it was answered, as real providers do.
   - (b) A marker on the line in the dependency's specification, such as `again`. Explicit, but nearly
     every request a dependency sends on its own may come again: webhooks are delivered at least once.
   - (c) **What a dependency sends may come more than once**: pbt may send it again, as a choice that
     shrinks towards once, as SQS delivers a message again. Every occurrence is checked against the line's
     block. The service's own `eventually` lines match one effect each (ADR 0040), so a second is an extra.
7. **What the receiver must do each time.**
   - (a) `answered with <fields>` on the line, as for a call the service makes (ADR 0031). Enough when the
     answer is all there is.
   - (b) **A block after the line, `-> { … }`, read as an action's body is**, with the occurrence as its
     stimulus: `expect response` for the receiver's answer, effect lines for what it does in reaction,
     `afterwards` lines, and `when` rules tried against the state at the occurrence. A report for a
     deposit that is already final is answered `204` and changes nothing; a first succeeded report makes
     it succeeded, credits the balance and tells analytics.
8. **Names an `eventually` line binds.** The line may be met after later steps have read the model, so a
   name it binds cannot be used by its action's `afterwards` lines or rules.
   - (a) The step holds until the line has matched, if it binds a name used outside it. Implicit: a reader
     cannot tell from the line whether it holds the step.
   - (b) **An `eventually` line may bind only names used in its own block**, which runs when the line is
     met. `pbt check` reports any other use. A value the action needs is bound by a line that is met in
     the step, as now.
9. **When a dependency's obligation is met.** In an imitation, pbt makes it happen, as it plays any part of
   a dependency's contract: at a step boundary it chooses, after the step that caused it, and again any
   number of times. When, and whether again, are choices of the test case, which shrink towards at once
   and once. pbt knows which obligation each request it sends fulfils, so its cause is never in doubt. A
   report shows it as a step of its own, with its cause, such as
   `provider: POST /webhooks/provider (from create#1)`.
10. **Which effect meets the service's own `eventually` line.** The service's effects are seen from
    outside, by when they arrive and what they hold. An effect in a later step is paired with that step's
    own lines or with a pending `eventually` line, by one matching, as ADR 0021 pairs a step's effects. The
    line's pattern should name what identifies its cause, such as the order a shipment is for, or an effect
    caused by a later step can meet it.
11. **Settling.** A line still pending when a test case's last step ends is still owed.
    - (a) Unchecked. A service that never does what it owes passes every test case.
    - (b) **The framework settles the system**: it makes every pending obligation of an imitated dependency
      happen, waits until the service is done (ADR 0037's idleness), and then reports every `eventually`
      line of the service's own that nothing matched. This is ADR 0027's settling, at its simplest point.
12. **The two specifications must agree.** A dependency's obligation towards the service and the service
    specification's line for it describe one request.
    - **A request a dependency owes that no line of the service's specification expects** is a mistake in
      the specifications: nothing says what the service does with it.
    - **A line that expects a request the dependency's specification never owes** fails at settling, also
      as a mistake in the specifications, not a violation of the service.

## Decision

1c, 2b, 3b, 4b, 5, 6c, 7b, 8b, 9, 10, 11b and 12.

### `create_intent`, in the provider's specification

The provider decides when it accepts an intent whether it will succeed (ADR 0031's option 5), and owes a
report of each step:

```text
  otherwise -> {
    expect response with
      status 200,
      body {
        "id": any id where id in intent_ids and id not in intents,
        "amount": amount,
        "currency": "dkk",
        "status": "processing",
        "metadata": {"deposit": deposit},
      }
    afterwards intents[id] becomes {…}
    afterwards replies[key] becomes id
    afterwards events[any p where p in event_ids and p not in events] becomes {…processing…}
    {
      afterwards events[any f where f in event_ids and f not in events and f != p] becomes {…succeeded…}
    } or {
      afterwards events[any f where f in event_ids and f not in events and f != p] becomes {…failed…}
    }
    // Each event is sent to the webhook later, perhaps more than once, in any order, signed.
    for each e in [p, f] {
      eventually expect http POST "{webhook_url}" with
        headers {
          "Content-Type": "application/json",
          "Provider-Signature": "t={unix_seconds(now)},v1={hmac_sha256(secret, "{unix_seconds(now)}.{json(events[e])}")}",
        },
        body json(events[e])
    }
  } or {
    …declined…
  }
```

### `create`, in the deposit service's specification

```text
action create(amount from amounts) {
  do http POST "/deposits" to deposits.api with body {"amount": amount}
  expect http POST "/v1/payment_intents" to provider.api with
    headers {"Idempotency-Key": any id where id not in deposits, ...},
    body {"amount": amount, "currency": "dkk", "metadata": {"deposit": id}}
  answered with status any answer
  when answer = 402           -> { … }
  // The provider created the intent, whether or not deposits got its answer, which only faults lose.
  when id in provider.replies -> {
    expect response with
      status any status where status = 201 and answer = 200 or status = 202 and answer = null,
      body {"id": id, "amount": amount, "status": "pending"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "pending"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
    // The provider reports on the intent later, perhaps more than once: the first final report settles
    // the deposit, and any other report changes nothing.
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
  otherwise                   -> { … }
}
```

The block names `id` and `amount` from `create`, so the deposit an event is for is not dug out of the
event. `type` is bound by the line and used only in its block. `forged` stays an action of its own: nobody
owes a forged webhook.

How the bugs that ADR 0031 finds without faults are found:

| Bug | What the framework draws | What fails |
|---|---|---|
| `duplicate-credit` | `create`; the succeeded report, twice; `balance` | `balance`'s response |
| `late-processing` | `create`; the succeeded report, then the processing one; `get` | `get`'s response |
| `ordered-event-ids` | as `late-processing` in the other order, the succeeded report's id sorting first | `get`'s response |
| `declined-as-paid` | `create`, declined | `create`'s response |
| `unsigned-accepted` | `forged` | its response |

### `fulfilment`, once faults are imitated

The same line states the open question's example where it is caused: once a placement reserves an order,
each of its shipments reaches the shipments queue, at this delivery or at a later one.

```text
    for each s in placed_shipments[m] {
      eventually expect sqs send to sqs.shipments with body s, group placed_order[m]
    }
```

How this combines with faults is left to the record on faults.

### Rules

- **`eventually <expect line> [-> { … }]`** stands among a rule's lines, among an action's lines outside its
  rules, or in a `for each` block. What the line matches must happen at least once after the step's
  stimulus, at this step or a later one, and by the time the test case has settled. It takes no `within`.
- **Who owes it** is who sends what the line matches: the specification's service, or the dependency
  named with `from`.
- **Names and state.** Names the action bound keep their values. State read in the line's own patterns is
  read as it is after the action. `now` in the line is the time of each occurrence. A name the line binds
  may be used only in its own block.
- **`-> { … }` after the line** is read as an action's body with the occurrence as its stimulus:
  `expect response` checks the receiver's answer, effect lines what the receiver does in reaction,
  `afterwards` lines change the model, and `when` rules are tried against the state at the occurrence.
- **What a dependency sends** may come more than once; each occurrence is a step of the test case, which pbt
  places at a step boundary it chooses, after the step that caused it. When, and how many times, are
  choices that shrink towards at once and once.
- **The service's own `eventually` lines** match one effect each. An effect in a later step is paired with
  that step's lines or with a pending `eventually` line, by one matching.
- **Settling.** After a test case's last step, the framework makes every pending obligation of an imitated
  dependency happen, waits until the service is done, and reports a line of the service's own that nothing
  matched as a `timeout` violation of the step that made it.
- **Disagreement between the specifications** (a request owed and not expected, or expected and never
  owed) is a mistake in the specifications.

### Not decided here

- **A deadline on an obligation**, such as a webhook within three days. It is a bound on the service's
  clock, which `do clock advance` moves, not on real time, and is decided when a specification needs one,
  such as a service that gives up waiting for a report.
- **Obligations that need time to pass**, such as a retry after a backoff. Settling does not move the
  clock; a test case that does not advance it far enough leaves such a line unmet at settling.
- **Exactly once, later, and a dependency that sends exactly once.** Whether a dependency's request may be
  ruled out from coming again is left until a dependency needs it.
- **Invariants with `eventually`**, and the other forms the open question on rules over the whole run lists
  (always, never after, only after), for rules that belong to no action.
- **Settling between steps.** Here the framework settles only at the end of a test case. Settling as a
  step it chooses, so that a read after settling can be checked, is ADR 0027's.
- **Work inside the service** that no imitation sees, such as a background job, whose end the framework
  cannot detect beyond idleness (ADR 0027's open question).

## Consequences

- A consequence that comes later is stated in the action that causes it, with the names it bound, and the
  chain a bug is about reads in one place.
- Two words, two questions: `within` for how fast, `eventually` for what is owed after later steps. Neither
  changes the other's meaning, and a line shows which it is.
- One line describes a request between a service and a dependency from either end: `eventually expect …`
  in the provider's specification, `eventually expect … from provider` in the service's. A dependency's
  sending action is no longer needed.
- A dependency's obligations become choices of the test case, as its other departures are, so a shrunk
  failure keeps only the late or repeated reports it needs, and each report names its cause.
- The service's own `eventually` lines are paired by pattern, not by cause: an effect a later step causes
  can meet one whose pattern does not tell them apart.
- Every test case ends with settling, which costs the time the service takes to deal with what was owed. A
  failure found there is reported at the step that made the obligation.
- If accepted, ADR 0031's provider and `deposits` specifications use it, and the open question on rules
  over the whole run (its obligations) is settled in part.
