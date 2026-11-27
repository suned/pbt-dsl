# 0060. State rules over the whole run in invariants

- **Status:** Proposed
- **Date:** 2026-11-25
- **Deciders:** project owner
- **Related:** [0019](0019-check-invariants-after-every-action.md),
  [0028](0028-generate-structured-and-invalid-input.md), [0034](0034-graphql-subscriptions-in-the-dsl.md),
  [0040](0040-make-the-dsl-s-syntax-consistent.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md),
  [0059](0059-keep-one-model-per-service-and-choose-per-run-how-each-runs.md); open question "Rules over
  the whole run"

## Context

Some rules are about the run as a whole, not about one action:

- a closed subscription hears nothing more (`rooms`);
- nothing is shipped for an order once it is cancelled (`fulfilment`);
- no response is a server error, whatever the action.

Today each is spread over several actions, and the first partly rests on a framework rule, that an event
nobody expected is a violation (ADR 0034). A reviewer has to rebuild the rule from several places, and
nothing states it, so nothing checks it independently of the actions that imply it. ADR 0059 makes it
matter more: what a team relies on about a partner, such as an amendment never arriving for an action that
was never announced, is a rule of this kind.

What exists to build on:

- **`invariant`** (ADR 0019): a list of conditions on the model, checked before the first action and
  after every action. ADR 0019 left room for more: "for now that is a list of conditions on the model".
- **The `expect` line**: a head that says what is observed, and patterns with `any <name> where
  <condition>`, whose conditions may read the model. Most heads say on their own what they observe: an
  effect names its destination (`sqs send to sqs.shipments`, `http POST … to "host:port"`), and an event
  or an end on a subscription names its handle, which belongs to one subscription of one service. One
  does not: `response` means the response to the action's own `do` line, which names the service and
  port.
- **`for each <name> in <collection> [if <condition>] { … }`**, which repeats an action's lines for each
  element of the model that meets the condition.
- **`eventually`** (ADR 0052): an effect line in an action that must be met at that step or a later one,
  by the time the test case has settled.
- **No rule over every response.** ADR 0028 added an `expect` line outside every action, which every
  response had to meet. ADR 0040 removed it as a second way to state an expectation (its 11c), and left
  "a rule over every response" to invariants that can say "always" or "never".

The open question names three extensions: **observations** (conditions on what the service did, not only
on the model), **scope** (a rule that holds from some point on), and **obligations** (something that must
follow). Its constraint is that the forms stay few, and that nested temporal operators would cost the
readability the extension is for.

## Options considered

1. **Where the rules go.**
   - (a) **In `invariant`**, which gains kinds of line. One construct for what holds over the run.
   - (b) A new declaration, such as `property`. A second construct beside `invariant`, and a choice for
     the author between them.
   - (c) Nowhere new: rules stay in the actions. The problem above.
2. **Observations.**
   - (a) **The `expect` line, as in an action.** In an invariant, `expect <head> …` means every
     observation with that head meets the pattern, and `expect no <head> …` means none does. Heads,
     patterns, `any`, `where` and `for each` are the ones actions use.
   - (b) The run's observations as collections in expressions. A second way to write what an `expect`
     line already writes.
   - (c) Temporal operators over observations (always, next, until). Nested, and hard to read.
3. **Scope: from when a rule holds.**
   - (a) **From the model.** A rule holds at every step, and what it ranges over, or its conditions, read
     the model, which the actions keep: a subscription is closed once `unsubscribe` has put it in a set
     of closed ones, an order is cancelled when its status says so. No new construct.
   - (b) A trigger naming an action, such as a block that holds from each step that applied a given
     action on, with that action's arguments bound. Nothing else in the language refers to an action by
     name, so it reads as a call, which it is not; and it is a second way to keep history beside the
     model.
   - (c) Triggers that are observations, and scopes with an end (`before`, `between`). More forms, for
     rules the model can state with a little more state.
4. **Obligations outside an action.**
   - (a) **None.** An obligation belongs to the action that causes it, where ADR 0052's `eventually`
     already states it.
   - (b) `eventually` lines in an invariant, with a trigger to count from. Needs 3b or 3c.
   - (c) A deadline across steps, such as a partner's correction within a day. Needs a decision on time
     across steps.
5. **How an invariant's lines relate to an action's lines.**
   - (a) **They check, and account for nothing.** An action's lines are still all a step may do: an
     effect no action line expects is still a violation, and an invariant's line does not make it
     allowed.
   - (b) They account for effects too, so an action need not state what an invariant does. Splits what a
     request does between two places, which the rule on effects exists to avoid.
6. **Responses**, whose head takes its meaning from the action's `do` line.
   - (a) **Not in invariants, for now.** Only heads that say on their own what they observe.
   - (b) `response from <service>.<port>` in invariants only. Two forms of one head.
   - (c) `response from <service>.<port>` everywhere, actions included: one meaning, as effect heads have,
     at the cost of a port repeated beside every `do` line and every specification changed. Amends
     ADR 0040's form of the `expect` line.
   - (d) `response` in an invariant meaning every response of every service. Cannot state a rule about one
     port's responses.

## Decision

1a, 2a, 3a, 4a, 5a, 6a. Responses in invariants (6b, 6c), triggers and scopes with an end (3b, 3c),
obligations in invariants (4b) and deadlines across steps (4c) stay in the open question, with invariants
of a specification imitated as a dependency (ADR 0031). The rule over every response that ADR 0040
deferred waits for 6.

### Rules

- **An invariant holds lines of three kinds**, each one sentence:
  - a **condition** holds before the first action and after every action (as today);
  - **`expect <head> [with …]`**: every observation with that head meets the pattern;
  - **`expect no <head> [with …]`**: no observation meets the pattern.
- **The heads are those that say on their own what they observe**: an effect, which names its destination
  (a send to a queue, a put to a bus, a request the service makes, a file), and an event or an end on a
  subscription, which names its handle. `expect response` stands only in an action; `pbt check` reports
  one in an invariant.
- **Patterns are an action's**: `any` binds, and a `where` condition may read the model and what the line
  bound. **`for each … [if …] { … }`** repeats lines in an invariant as in an action.
- **The model they read** is the state after the step that made the observation: once `unsubscribe` has
  put `s` among the closed subscriptions, an event on `s` in that step or a later one is one on a closed
  subscription.
- **When they are checked**: against each step's observations, at that step, once the step's own lines are
  (ADR 0053), and after the step's `afterwards` lines have changed the model.
- **They account for nothing.** Every effect must still be expected by a line of the step that caused it.
  An invariant's line neither allows an effect nor uses one up, so two invariants may be met by the same
  effect.
- **A failure is an `invariant` violation** naming the invariant, its line and the step whose observation
  broke it. Its check is named after the invariant, so that shrinking keeps it however it was revealed.
- **An `expect` line stands in an action or in an invariant**, never at the top level.

### The rules above, in the proposed syntax

```text
// rooms: a closed subscription hears nothing more. unsubscribe adds s to closed.
invariant closed_subscriptions_hear_nothing {
  for each s in closed {
    expect no event on s
  }
}

// fulfilment: nothing is shipped for a cancelled order.
invariant nothing_ships_for_a_cancelled_order {
  for each id in orders if orders[id]["status"] == "cancelled" {
    expect no sqs send to sqs.shipments with group id
  }
}
```

## Consequences

- A rule over the run is written once, where a reviewer finds it, and checked independently of the actions
  that imply it: an action whose rules wrongly allow a shipment for a cancelled order is caught by the
  invariant when the service ships.
- `invariant` stays the one construct for what holds over the run, and gains the `expect` line and
  `for each`, as actions write them. Nothing new is nested, and nothing refers to an action by name.
- A rule needs its history in the model. Where the actions do not keep it, the specification keeps a little
  more state for the rule, as `rooms` would keep the subscriptions it closed.
- "No `5xx`" still cannot be stated once; a GraphQL specification states the status in every response
  line until responses come to invariants.
- Each `expect` and `expect no` line is judged against every observation, so specifications with many such
  lines make each step slower.
- What is left in the open question: responses in invariants, triggers and scopes with an end, obligations
  outside an action, deadlines across steps, and invariants of an imitated specification.
- `language.md` gains the two kinds of line and `for each` in its section on invariants once this is
  accepted.
