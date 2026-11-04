# 0039. Mark an action's stimulus with `do`

- **Status:** Accepted; the request line goes `to <service>.<port>`, and `do close` is `do graphql close`, by [0040](0040-make-the-dsl-s-syntax-consistent.md)
- **Date:** 2026-11-02
- **Deciders:** project owner
- **Related:** [0012](0012-syntax-of-the-dsl-version-1.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [0034](0034-graphql-subscriptions-in-the-dsl.md),
  [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md)

## Context

An action is one step: one thing pbt does, then the rules, the expectations and the changes to the model
that follow from it. A reader finds what the action does by its first line. Today that line is one of:

- `request <protocol> <head> on <port> [with …]`, a request to the service
  ([ADR 0012](0012-syntax-of-the-dsl-version-1.md), generalised by
  [ADR 0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md));
- `close <handle>`, which ends a subscription ([ADR 0034](0034-graphql-subscriptions-in-the-dsl.md));
- nothing, for an action that moves time: its only line is `afterwards now becomes …`
  ([ADR 0020](0020-time-in-the-dsl.md)).

[ADR 0038](0038-imitated-infrastructure-in-the-dsl.md) adds what pbt does with imitated infrastructure:
sending a message to a queue, as another service would, and delivering one to the service. Neither is a
request to the service. A send goes to the queue; a delivery is, on the wire, the service asking SQS for
messages. `request` does not fit them, and a draft of ADR 0038 that started such lines with the
dependency's name made it hard to see, at a glance, which line of an action is the one that does
something.

Moving time is the same kind of thing. The user's model is that pbt decides when a request is sent, when a
message is sent and delivered, and when time passes. [ADR 0025](0025-control-the-service-s-infrastructure-within-its-contract.md)
calls the clock infrastructure the framework *is*, and asks that everything the environment does be one
construct. Since ADR 0038, time passing is also what makes a message visible again after its visibility
timeout.

Effect lines mirror the stimulus: ADR 0021's `expect http POST "/events" on "hooks.test:80"` is the line a
request would be, after `expect`. ADR 0038's `expect sqs send on shipments …` mirrors a send in the same
way.

## Options considered

1. **Keep `request`, and start a line that acts on infrastructure with the dependency's name**
   (`sqs send any m on orders …`). Every action that does something then starts in one of two ways, and
   the second is a name, not a keyword, so the line that does something does not stand out.
2. **Keep `request` for the service, and add a second keyword for infrastructure**, such as `perform`.
   Two words for the same role, and a line drawn between the test acting and the infrastructure acting,
   which the user does not think in terms of.
3. **One keyword for every stimulus, in place of `request`.** Candidates:
   - `send`: wrong for a delivery, for `close` and for time;
   - `call`: reads as a remote procedure call, and wrongly for a delivery;
   - `perform`: clear, but heavy on a line every action has;
   - **`do`**: short, and general, which is what a word whose only job is to mark the stimulus should be.
     What the stimulus is, is said by what follows it.
4. **`close <handle>`.**
   - (a) Kept as it is, a stimulus without the keyword.
   - (b) **`do close <handle>`**, so that the rule has no exception.
5. **Moving time.**
   - (a) Kept as ADR 0020 has it: an action without a stimulus line, whose `afterwards` lines set `now`.
     Time is then part of the model: only the specification changes it, and the framework makes the
     service's clock and the imitations' timers follow. It can be computed like any state, and moved
     backwards. But ADR 0037 already lets the framework move the clock itself, to an imitation's next
     deadline, so that a message not deleted is delivered again without every specification writing a
     time step. Then `now` changes without a line of the specification saying so, and time is the
     environment's, not the model's. It is also the one action whose first line does not say what it
     does.
   - (b) A keyword of its own after `do`, such as `do wait <duration>`. Reads well, but the clock is then
     unlike the other things pbt controls, and the clocks ADR 0025 foresees, one for each machine of a
     service run as several, would need more words.
   - (c) **The clock as something the framework provides, written as an imitated dependency is**:
     `do clock advance <duration>`. `clock` is a built-in name, and `advance` an operation of it, declared
     as an imitation declares its operations (ADR 0037). A clock for each machine would later be
     `do clock advance <duration> on <port>`, with the `on` that a dependency's operations already have.

## Decision

3 with `do`, 4b and 5c, if accepted. This amends ADR 0012's and ADR 0032's request line, ADR 0034's
`close`, and ADR 0020's actions without a request and `afterwards now becomes`.

- **Every action has exactly one `do` line**, its first, and it is the one thing pbt does in that step:
  - `do <protocol> <head> on <port> [with <field> <value>, …]`: a request to the service, as `request`
    was. Everything ADR 0032 decides about the head, the fields and the settings is unchanged.
  - `do <dependency> <head> [on <resource>] [with <field> <value>, …]`: an operation of an imitated
    dependency (ADR 0038). `on` is left out for a dependency without resources, such as the clock.
  - `do close <handle>`: ends a subscription, as `close` did.
  - `do clock advance <duration>`: moves time forward by the duration. The service's clock follows, as
    ADR 0020 decides, and so do the timers of every imitation (ADR 0037). The duration is an expression,
    as in `do clock advance delay`, and must be longer than nothing.
- **`now` is unchanged**: the current time, read in rules, `expect` lines and `afterwards` lines, with the
  meaning ADR 0020 gives it. It is the clock's state, held by the framework and read by the
  specification, and keeps its short name rather than `clock.now`. The specification moves it only with
  `do clock …`: `afterwards now becomes …` is no longer allowed, in a time step or in any other action.
- **An effect line is `expect` followed by the line pbt would write to do the same thing, without `do`.**
  `expect http POST "/events" on "hooks.test:80" with body …` and `expect sqs send on shipments with
  body …` are both this, and every later kind of effect follows it. A destination the service sends to is
  written out, as ADR 0021 decides.
- **`do`, `close`, `clock` and the other keywords** may not name a protocol, a dependency or a resource.
- **`request` is no longer a keyword.** The parser reports a line that starts with it, and an
  `afterwards` line that sets `now`, with a message that names the new form, so that a specification
  written before this record is easy to update.

### In the new syntax

```text
action withdraw(id from ids, amount from amounts) {
  do http POST "/accounts/{id}/withdraw" on api with body {"amount": amount}
  when id not in balances    -> expect status 404, body {"error": "not_found"}
  when amount > balances[id] -> expect status 409, body {"error": "insufficient_funds"}
  otherwise                  -> {
    expect status 200, body {"balance": balances[id] - amount}
    afterwards balances[id] becomes balances[id] - amount
  }
}

action unsubscribe(s from subscriptions) {
  do close s
  afterwards s not in listening
}

// Time passes between requests.
action timestep(delay from delays) {
  do clock advance delay
}
```

### Not decided here

- **Moving time backwards.** ADR 0020 allows `now` to move back, as a wall clock does when it is
  corrected; no corpus entry does. A `set <time>` operation of the clock, `do clock set now - 1h`, is the
  natural form when one does.
- **A clock for each machine**, and time that passes during a request: both remain open questions, and
  fit `do clock … on <port>` and a later field.
- **When the framework moves time on its own**, as ADR 0037 allows: always, only when the specification
  has a time step, or within a bound it states. It is a departure of the same kind as a fault, and is
  decided with the record on faults.
- **ADR 0031's actions that only change a dependency's own state**, such as the provider emitting an
  event (`processing`, `succeed`). They have no stimulus line, which "exactly one `do` line" does not
  allow. ADR 0031 is proposed; how they are written is settled when it is revisited.

## Consequences

- One rule tells a reader where an action's stimulus is, whatever it acts on: the `do` line, which every
  action has.
- The mirror between a stimulus and an effect line holds for every protocol and every imitation, not
  only HTTP.
- Time is controlled the way infrastructure is, so the clocks of ADR 0025 and other things pbt does to the
  environment, such as restarting a process, have a form to take.
- An action can no longer move time and send a request at once, as ADR 0020 allowed; no specification
  does.
- Every corpus specification changes: 47 request lines in eight files, the `close` line in `rooms.pbt` and
  the time step in `sessions.pbt`. The change is mechanical and made in the same change as the parser,
  with no period in which both forms are accepted, since there are no specifications outside the
  repository.
- `docs/language.md` is updated in the same change. Accepted ADRs keep their old forms in their examples,
  as they are immutable; the status lines of ADRs 0012, 0020, 0032 and 0034 note this amendment once it is
  accepted.
- ADR 0031's `request provider.deliver(e)` becomes `do provider.deliver(e)`, and ADR 0035's request lines
  `do <protocol> … on <port>`, if they are accepted.
