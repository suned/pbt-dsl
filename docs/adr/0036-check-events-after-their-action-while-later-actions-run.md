# 0036. Check events after their action, while later actions run

- **Status:** Superseded by [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md)
- **Date:** 2026-10-31
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0021](0021-effects-in-the-dsl.md),
  [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md),
  [0030](0030-resources-in-the-dsl.md), [0034](0034-graphql-subscriptions-in-the-dsl.md)

## Context

ADR 0034 makes a subscription's events effects (ADR 0021), with ADR 0030's rule for when an action ends:
once its response is read and every effect line with a bound has been matched or its bound has passed. An
event belongs to the action during which it arrives, or to the next action if it arrives between actions,
and nothing that arrives after the last action is checked.

That rule ends an action as soon as its lines are satisfied. It cannot also wait for what should *not*
come. Implementing `rooms` showed what that costs:

- **An extra event that comes just after its action** is judged by the next action. If there is no next
  action, it is never judged. In `double-delivery`, a viewer's first subscription hears every message
  twice. The second copy often arrives once `post` has ended, so it is reported against whatever action
  follows. Shrinking cannot delete that action without losing the failure. The variant is caught after
  about 120 test cases, but shrinking stops at the runtime's cap of 1,000 attempts with 7 steps, where the
  minimal case has 4.
- **An event after `close`** is the same. In `heard-after-close`, a closed subscription still hears later
  messages. The step that shows it is a `post` after the `close`, and the leaked event usually arrives
  after that `post` has ended. It was not found in 500 test cases.

Making each action wait out the bound of every event line it could have fixes both. With that, the first
variant shrank to its 4 steps, and the second was found in 97 test cases on a trimmed specification. But
the wait costs every such action its whole bound in real time, typically 100 ms, even when nothing more
comes.

The framework already reads every open subscription in the background for the whole test case, and keeps
each event with the time it arrived. What is missing is a way to judge an action's events later, without
holding up the actions that follow.

## Options considered

1. **(a) Wait out the bound of every event line.** An action that has event lines lasts until their bounds
   have passed, whether or not they have matched. It is simple, and every report stays at the step that
   failed. Every such action costs its full bound in real time.
2. **(b) Keep ADR 0030's rule.** It catches both bugs only by chance, and shrinking stalls on them, so
   `rooms` would need large budgets. These are bugs that subscriptions are tested to find.
3. **(c) Event windows, judged once they close.** Each action's event lines are open from the action's
   start until their bounds, while later actions run. An event is paired with a line from any window that
   was open when it arrived. A window is judged once it has closed, and at the end of a test case the
   framework waits for the last windows to close. No action waits for its events. A violation can be
   found while a later step runs.
4. **(d) A set of pending events in the model, checked whenever events arrive.** This is ADR 0027's
   machinery for eventual consistency, which is still proposed. It is more general than this needs, and it
   would tie subscriptions to a decision that has not been made.

## Decision

We will take option 3: subscription events are judged in **windows**, after their action, while later
actions run.

- **Scope.** Only `expect event` and `expect end` lines (ADR 0034) get windows. Other effect lines, such as
  outbound calls, connections and files, keep ADR 0030's rule.
- **A line's window** runs from the start of its action to the line's bound (`within`). A line without
  `within` closes once the action's response has been read. For an opening, this is when the framework
  stopped waiting for it.
- **Pairing.** An event can satisfy a line if:
  - it is on the line's subscription;
  - its fields match the line's pattern, with the arguments, state and bindings the action had;
  - it arrived inside the line's window.

  Events and lines are paired as one matching over every window, so windows may overlap. An event that
  comes while two actions' windows are open goes to whichever line it fits. When it fits both, it goes
  wherever lets every line be paired. Within one action, events are paired without regard to order, as
  ADR 0021's effects are.
- **Judging.** A pairing becomes final only once nothing that arrives later could change it:
  - A line still unpaired after its window has closed is a `timeout` violation of its action, which shows
    the line and its bound. If an event that came too late would have matched it, the report says how
    long that event took.
  - An event that no line takes, once every window it could have joined has closed, is an `effect`
    violation of the action during which it arrived. Under ADR 0021's closed world, it is something that
    happened that nothing accounts for. An event that arrived while no action ran belongs to the last
    action that started before it.

  The report names the step that the violation belongs to, which may be earlier than the step being run
  when it was found. Windows are judged after every action, so a violation is reported as soon as it is
  certain.
- **The end of a test case.** The framework waits until the last window has closed, judges the remaining
  windows, and only then closes the subscriptions that are still open. An event that arrives after that is
  not checked. The runtime's state machine gains a step at the end of each test case for this.
- **Event lines cannot bind with `any`.** The model moves past an action before its events are judged, so
  a value bound from an event would not exist when the next action reads the state. A binding in an event
  or end line is an error when the specification is loaded, as it already is for a line with `for each`.
  The alternative, making an action whose event lines bind wait for them, would give actions two timing
  rules. The values an event carries are usually known from the response that caused it.
- **Openings still wait.** An opening's `within` is how long the subscription may take to come into effect
  (ADR 0034), and the next action relies on it being in effect. That is unchanged.

This amends ADR 0034 on which action an event belongs to (its decision 4) and on the end of a test case.
The rest of ADR 0034 stands.

## Consequences

- Actions no longer wait for their events. A test case in `rooms` no longer spends 100 ms on every
  `post`, `edit` and `delete_room` that a subscription hears of.
- Shrinking keeps failing at the same place. The wait at the end of a test case still judges the last step
  after the steps that follow it have been deleted, so `double-delivery` and `heard-after-close` can shrink
  to their minimal cases.
- A violation can be found while a later step runs. The report names the step it belongs to, but the run
  executed some steps after it.
- Each test case ends with a wait of up to the largest bound among its last event lines.
- An event that matches a line of a later action, with the same subscription and the same fields, can
  satisfy that line instead of being reported as extra. This hides a duplicate only when the specification
  expects that same event again, which is rare.
- Bounded effects other than events keep ADR 0030's rule, which has the same gap for an outbound call
  made, or a file written, just after its action. Whether they should get windows too is an open question.
- ADR 0034's status line records that this ADR amends it, once this ADR is accepted.
