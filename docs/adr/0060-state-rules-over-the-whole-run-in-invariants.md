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
- once an order's cancellation has been delivered, nothing is shipped for it (`fulfilment`);
- every line of an order that was reserved is shipped, even when the first send failed and the shipment
  goes out on a redelivery (`fulfilment`);
- no response is a server error, whatever the action.

Today each is spread over several actions and the state they keep, and the first partly rests on a
framework rule, that an event nobody expected is a violation (ADR 0034). A reviewer has to rebuild the
rule from several places, and nothing states it, so nothing checks it independently of the actions that
imply it. ADR 0059 makes it matter more: a partner's specification describes what the partner does, and
what a team relies on about a partner, such as an amendment never arriving without its original, is a rule
of this kind.

What exists to build on:

- **`invariant`** (ADR 0019): a list of conditions on the model, checked before the first action and
  after every action. ADR 0019 left room for more: "for now that is a list of conditions on the model".
- **`eventually`** (ADR 0052): an effect line in an action that must be met at that step or a later one,
  by the time the test case has settled, seeing the state as it is after the action.
- **No rule over every response.** ADR 0028 added an `expect` line outside every action, which every
  response had to meet. ADR 0040 removed it as a second way to state an expectation (its 11c): an
  `expect` line stands only in an action, and "a rule over every response waits for invariants that can
  say 'always' or 'never'". A GraphQL specification that must not answer with a `5xx` states the status
  in every response line until then.

The open question names three extensions, which can be decided separately: **observations** (conditions
on what the service did, not only on the model), **scope** (a rule that holds from some point on), and
**obligations** (something that must follow). Its constraint is that the forms stay few: a small fixed set
covers most rules written in practice (Dwyer, Avrunin and Corbett's property specification patterns), and
nested temporal operators would cost the readability the extension is for.

## Options considered

1. **Where the rules go.**
   - (a) **In `invariant`**, which gains kinds of line. One construct for what holds over the run.
   - (b) A new declaration, such as `property`. A second construct beside `invariant`, and a choice for
     the author between them.
   - (c) Nowhere new: keep history in the model and rules in the actions. Smallest, and the problem above.
2. **Observations.**
   - (a) **The `expect` line, as in an action.** `expect <head> with …` in an invariant means every
     observation of that head meets the pattern; `expect no <head> with …` means none does. The heads,
     patterns, `any` and `where` are the ones actions use, so what an observation is needs no new words.
   - (b) The run's observations as collections in expressions, such as every response, ranged over with
     `for each`. More general, and a second way to write what an `expect` line already writes.
   - (c) Temporal operators over observations (always, next, until). Nested, and hard to read.
3. **Scope.**
   - (a) **`after <action>(<patterns>) [if <condition>] { … }`**: the lines in the block hold for what
     is observed from that step on, once for each step that applied the action, with the arguments bound
     by the patterns (`any s`) and the state as it is after that step, as an `eventually` line sees it.
     `if` is the `if` of `for each`.
   - (b) Also `before`, and `between … and …`. The patterns' "only after" and scopes with an end. More
     forms; "only after" can be stated with the model, as an `expect no` whose `where` reads a set the
     actions keep.
   - (c) Triggers that are observations, not actions ("after the service sends …"). The service's
     effects are already paired with the actions that cause them, so an action is the natural point.
4. **Obligations.**
   - (a) **`eventually expect …` inside `after`**, with ADR 0052's meaning: met at the trigger's step or a
     later one, by the time the test case has settled.
   - (b) With a deadline, `within` a duration. ADR 0052 keeps `within` for how fast a step's effects come,
     and a deadline across steps needs a decision on whose clock and from when; and the partners of ADR
     0059 need one ("a correction within a day").
5. **How invariant lines relate to an action's lines.**
   - (a) **They check, and account for nothing.** An action's lines are still all a step may do (the rule
     on effects): an effect no action line expects is still a violation, and an invariant's line does not
     make it allowed. An invariant states the rule a second time, independently, and in one place.
   - (b) They account for effects too, so an action need not state what an invariant does. Splits what a
     request does between two places, which the rule on effects exists to avoid.
6. **The rule over every response that ADR 0040 deferred.**
   - (a) **An `expect` line in an invariant**, the form ADR 0040 waited for. An `expect` line still
     stands only in an action or an invariant, never at the top level.
   - (b) An `expect` line at the top level again, beside invariants. Reverses ADR 0040's 11c for no gain.
7. **Invariants of a specification imitated as a dependency** (ADR 0031), whose observations are what the
   imitation sends. Constraining an imitation's choices by them is a separate question.

## Decision

1a, 2a, 3a, 4a, 5a, 6a. Deadlines (4b), other scopes (3b), triggers that are observations (3c) and
invariants of an imitated specification (7) stay open.

### Rules

- **An invariant holds lines of four kinds.** Each is one sentence:
  - a **condition** holds in the state before the first action and after every action (as today);
  - **`expect <head> [with …]`**: every observation with that head, such as every response or every send
    to a queue, meets the pattern;
  - **`expect no <head> [with …]`**: no observation meets the pattern;
  - **`after <action>(<patterns>) [if <condition>] { … }`**: the lines in the block hold from each step
    that applied the action on, that step included; in it, `eventually expect …` must be met by the time
    the test case has settled.
- **Names and state in `after`.** The patterns bind the action's arguments, as `any` does in a response.
  The condition and the lines see the state as it is after that step, as an `eventually` line does
  (ADR 0052); a condition in the block holds in every state from then on. `for each` repeats lines in a
  block, as in an action.
- **When they are checked.** `expect` and `expect no` lines are judged against each step's observations, at
  that step, once its own lines are (ADR 0053). Conditions are checked after each step, as today.
  `eventually` lines in `after` are checked when the test case settles.
- **They account for nothing.** Every effect must still be expected by a line of the step that caused it.
  An invariant's line neither allows an effect nor uses one up: two invariants may be met by the same
  effect, and an `eventually` line in an invariant by an effect an action's line also expects.
- **A failure is an `invariant` violation** naming the invariant and its line, the step that applied an
  `after`'s action, and the step whose observation broke it or, for an `eventually` line, "owed since
  step N". Its check is named after the invariant, so that shrinking keeps it however it was revealed.
- **A rule over every response is an `expect` line in an invariant**, as ADR 0040 left it to be. An
  `expect` line stands in an action or in an invariant; `pbt check` still reports one at the top level.

### The rules above, in the proposed syntax

```text
invariant no_server_errors {
  expect response with status any code where code < 500
}

// rooms: a closed subscription hears nothing more.
invariant closed_subscriptions_hear_nothing {
  after unsubscribe(any s) {
    expect no event on s
  }
}

// fulfilment: once a cancellation is delivered, nothing is shipped for its order.
invariant nothing_ships_after_cancellation {
  after cancellation(any m) {
    expect no sqs send to sqs.shipments with group cancelled_order[m]
  }
}

// fulfilment: every line of a reserved order is shipped, perhaps on a redelivery.
invariant reserved_lines_are_shipped {
  after placement(any m) if orders[placed_order[m]]["status"] == "reserved" {
    for each s in placed_shipments[m] {
      eventually expect sqs send to sqs.shipments with body s, group placed_order[m]
    }
  }
}
```

## Consequences

- A rule over the run is written once, where a reviewer finds it, and checked independently of the actions
  that imply it: an action whose rules wrongly allow a shipment after a cancellation is caught by the
  invariant when the service ships.
- `invariant` stays the one construct for what holds over the run, with four kinds of line, each
  explainable in a sentence; nothing is nested.
- What is checked grows with the run: each `after` adds a scope for each step that applied its action, and
  each `expect no` and `expect` line is judged against every observation. Specifications with many
  triggers may make each step slower.
- Rules that need a deadline across steps, such as a partner's correction within a day, wait for 4b,
  which needs a decision on time across steps.
- `language.md` gains the forms in its section on invariants once this is accepted, and the open question
  keeps what is left: deadlines, other scopes, triggers that are observations, and invariants of imitated
  specifications.
