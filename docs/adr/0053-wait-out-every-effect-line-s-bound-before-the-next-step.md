# 0053. Wait out every effect line's bound before the next step

- **Status:** Accepted
- **Date:** 2026-11-16
- **Deciders:** project owner
- **Related:** [0021](0021-effects-in-the-dsl.md), [0030](0030-resources-in-the-dsl.md),
  [0034](0034-graphql-subscriptions-in-the-dsl.md),
  [0036](0036-check-events-after-their-action-while-later-actions-run.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md),
  [0052](0052-expect-what-must-happen-later-with-eventually.md),
  [open questions: late effects other than events](../open-questions.md#dsl)

## Context

`within <duration>` on an effect line bounds how long after the start of its step the effect may take
([ADR 0030](0030-resources-in-the-dsl.md)). Two rules decide when the next step may start:

- **ADR 0030**, for files, outbound HTTP requests and connections: the step ends once every bounded line
  has matched or its bound has passed.
- **[ADR 0036](0036-check-events-after-their-action-while-later-actions-run.md)**, for a subscription's
  events: the step does not wait at all. Each event line is a window from the start of its step to its
  bound, which stays open while later steps run, and events are paired with lines from any window open
  when they arrived, by one matching over every window.

ADR 0036 chose windows over making each step wait out its bound (its option a), which it found to work but
to cost the bound in real time on every step with event lines, 100 ms in `rooms`. Two problems with the
choice have since come to light:

- **Windows attribute an event by when it arrived, not by what caused it.** The framework sees the service
  as a black box. Once a later step has started inside an earlier step's window, an event that matches the
  earlier line may have been caused by either. A service that buffers its events and sends them when the
  next request arrives sends a `post`'s event during the following `post`, inside both windows: both
  lines are paired, and the bug passes. It is caught only when the `post` is the last step, by the wait at
  the end of the test case. ADR 0036's consequences note the narrower case of a duplicate that satisfies a
  later line; the late event is the same gap.
- **The rule is hard to explain.** `within` means the same bound on every line, but whether the next step
  waits for it depends on the kind of line, and on event lines it does not. ADR 0036 forbade binding on
  event lines because of it. Discussing ADR 0052 showed how easily the difference is read as a second
  meaning of `within`, "later steps may come first".

ADR 0030's rule has a gap of its own: once a bounded line has matched, the step ends, so a second
notification or a second write that comes just after, within the bound, is judged by the next step or not at
all. The open question on late effects other than events keeps it.

## Options considered

1. **Keep both rules**, and record the gap. Fast, and the gap is rarely hit, but it misses a real class of
   bug, and the rule stays hard to explain.
2. **Make overlap a choice of the test case**: before each step, the framework draws whether to wait out
   the open windows first. Some test cases then separate steps and catch the late event, most stay fast.
   But the rule a user must understand becomes more complicated, not less.
3. **One rule: a step lasts until every bound of its effect lines has passed.** The next step starts only
   then, whether or not the lines have matched. Anything that arrives in a step was caused by that step or
   by nothing, so an extra or late effect is judged at the step that caused it. It costs every step with a
   bounded effect line its largest bound in real time.
4. **End a step when every line is satisfied or its bound has passed**, as `expect response within` does.
   One rule for every line, and fast. But an effect line is satisfied only when the effect it expects has
   come *and* nothing else has: under ADR 0021's closed world, an effect that no line accounts for is a
   violation. The first is known when the effect arrives; the second only when the bound has passed,
   since an extra may arrive until then. Ending at the first match is ADR 0030's rule and its gap: in
   `double-delivery` the expected event comes and its copy 20 ms later, and the copy is judged by the
   next step or not at all. A response has no second half, since a request has one response, so for it
   the two rules agree. Stated once for both: a step ends when nothing it expects or forbids can still
   arrive.
5. **End a step when every line has matched and the service has gone quiet**, by ADR 0038's idleness: it
   has sent nothing new for a moment. Fast, and it catches an extra that comes promptly. But an extra that
   comes after the quiet moment is missed again, and the length of "a moment" becomes a setting with a
   consequence for correctness, the kind of hidden trade-off this record removes.
6. **The same for every `within`, the response's included.** One sentence for the whole language, "every
   `within` makes pbt wait until it has passed". But a response is one thing: once it has come, nothing is
   left for its bound to catch, and effects without a bound are already awaited until the service is done
   (ADR 0038). Waiting out a response's bound would cost `canvases` 50 to 100 ms on every request for
   nothing.

## Decision

Option 3. This supersedes ADR 0036, and amends ADR 0030's rule for when a step ends.

- **A step lasts until every `within` on its effect lines has passed**, measured from the start of the
  step: file, HTTP and connection lines, a subscription's event and end lines, and lines for calls to an
  imitated dependency. The next step starts only then. A line that matched early does not end the step
  early.
- **Everything that arrives during a step is the step's.** A line still unmatched when its bound passes is
  a `timeout` violation; an effect that no line accounts for is an `effect` violation (ADR 0021), both of
  that step.
- **`expect response within`** stays the time by which the response must come (ADR 0030). The step does not
  wait out its remainder: once a response has come, nothing more about it can arrive (option 4).
- **Lines without `within`** are met by the time the step ends, which is when the service is done
  (ADR 0038), as now.
- **Event and end lines may bind with `any`**, as any effect line may: their step holds until they have
  been judged, which was ADR 0036's reason to forbid it.
- **No wait at the end of a test case** beyond the last step's own: ADR 0036's step for closing the last
  windows goes away.

## Consequences

- One rule tells a user when the next step starts: when every bound of the step's effect lines has passed,
  and the service is done.
- A late or extra effect is judged at the step that caused it, for every kind of effect. A service that
  sends a step's events during the next one fails at that step, and so does a second notification that
  comes just after the first.
- Every step with a bounded effect line costs its largest bound in real time, whatever the service does.
  In `rooms`, 100 ms for every `post`, `edit` and `delete_room` that a subscription hears of. ADR 0036
  measured this option: `double-delivery` shrank to its 4 steps, and `heard-after-close` was found in 97
  test cases. Specifications should give bounds that are as tight as the service allows.
- Reports always name the step that is running; a violation is never found while a later step runs.
- The runtime's event windows, the matching over every window and the closing step at the end of a test
  case are removed. `docs/language.md`'s sections on effects, resources and subscriptions are updated in
  the same change.
- ADR 0036's status becomes "Superseded by 0053", and ADR 0034's status line, which records ADR 0036's
  amendment, records this one instead.
- `within` keeps one meaning, a bound on speed. Something owed after later steps, as ADR 0052 discusses,
  is a separate concept.
- The open question on late effects other than events is settled and removed.
