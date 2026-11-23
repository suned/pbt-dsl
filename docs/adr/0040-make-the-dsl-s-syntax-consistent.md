# 0040. Make the DSL's syntax consistent

- **Status:** Accepted; `where` after the `any` it constrains, by [0042](0042-write-a-condition-on-a-matched-value-beside-its-any.md); `answered with` on effect lines, by [0031](0031-imitated-dependencies-in-the-dsl.md); `eventually` before an `expect` line, by [0052](0052-expect-what-must-happen-later-with-eventually.md)
- **Date:** 2026-11-04
- **Deciders:** project owner
- **Related:** [0012](0012-syntax-of-the-dsl-version-1.md),
  [0017](0017-test-services-that-depend-on-other-services.md),
  [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md), [0022](0022-pin-test-cases-in-the-specification.md),
  [0028](0028-generate-structured-and-invalid-input.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [0033](0033-graphql-in-the-dsl.md), [0034](0034-graphql-subscriptions-in-the-dsl.md),
  [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0039](0039-mark-an-action-s-stimulus-with-do.md)

## Context

The DSL's syntax was decided one feature at a time, across ADRs 0012 to 0039. Each choice was reasoned
locally, and together they now say similar things in different ways. This record collects the changes
that make the language read as one design. It is written over one review of the syntax, a decision at a
time, and is accepted or rejected as a whole.

### Operations on values

Three forms apply an operation to a value:

- `count(store)`, a function call ([ADR 0012](0012-syntax-of-the-dsl-version-1.md)), the only one in the
  accepted language;
- `ttl as seconds` and `(now + ttl) as unix seconds`, a conversion written after its operand
  ([ADR 0020](0020-time-in-the-dsl.md)), which binds more tightly than arithmetic, so a sum needs
  parentheses;
- `sum of balances[id] for each id in balances`, an aggregate written before its operand
  ([ADR 0019](0019-check-invariants-after-every-action.md)), which ends after the name of its collection,
  so in `canvases.pbt` `sum of width[n] * height[n] for each n in width + w * h > 4194304` adds `w * h` to
  the sum.

`for each` ([ADR 0019](0019-check-invariants-after-every-action.md), extended by later records) does four
jobs:

- a condition on every element: `balances[id] >= 0 for each id in balances` in three invariants, and in
  `fulfilment.pbt` a rule's condition,
  `when l["sku"] in stock and l["quantity"] <= stock[l["sku"]] for each l in placed_lines[m] -> …`, and
  an expectation, `expect deleted (s in sqs.shipments for each s in placed_shipments[m])`;
- the sum above;
- a list, `[{…} for each l in placement["lines"]]`;
- an `expect` or `afterwards` line repeated for each element:
  `expect end on s, within 100ms for each s in listening where listening[s] = room`.

`for each` binds most loosely, so in `fulfilment.pbt`'s rule it takes the whole `and` to its left, and the
expectation needs parentheses to keep it inside `expect deleted`. Only the last job is not a value. A repeated
`expect` line is an expectation of an effect, matched against what the service did: a file or an HTTP line
matches exactly one effect, so two equal files expect two, where two equal conditions are one (ADR 0021); a
dependency's line matches every call it describes (ADR 0038). An `afterwards` line is one of a few forms from
which pbt computes the next state, not a condition. Neither can be an operation's argument. At the end of a
line, `for each` also reads as part of the clause before it, here `within 100ms`.

[ADR 0031](0031-imitated-dependencies-in-the-dsl.md), proposed, adds `json(v)` and `hmac_sha256(key, text)`
as function calls.

ADR 0020 chose `as` over functions because `seconds(ttl)` reads as making a duration, and because `as` could
later work in a pattern, reading a value from the wire (`any expires as unix seconds`). ADR 0019 chose
`sum of` over `sum(values(balances))`, a function that exists only to be passed to another.

To the person reading a specification these are all the same thing: a value turned into another. Which
form an operation takes should not depend on whether it converts a representation or computes something
new, nor on how many inputs it has: `json` and `hmac_sha256` belong together.

User-defined operations, such as the named conditions in `docs/open-questions.md`, are likely. They take
arguments, and would be written as calls. Built-in operations written any other way would then split the
syntax by who defined an operation.

[ADR 0022](0022-pin-test-cases-in-the-specification.md), proposed, writes a step of a kept case as
`deposit id 1, amount 1`. An action is declared like a function, `action deposit(id from ids, …)`, so a
step written as a call, `deposit(id 1, amount 1)`, is the natural form; that is for ADR 0022 to decide.
A step and an operation on values then look alike. They are the same idea, something named applied to
arguments, and never appear in the same place: a step is a line of a `case`, an operation is part of an
expression.

### Where a line acts

`on` follows the place a `do` or `expect` line acts on, whatever that place is to the line:

| Line | After `on` | The place is |
|---|---|---|
| `do http GET "/size" on api` ([ADR 0012](0012-syntax-of-the-dsl-version-1.md), [ADR 0039](0039-mark-an-action-s-stimulus-with-do.md)) | a port of the service | where pbt sends |
| `expect http POST "/events" on "hooks.test:80"`, `expect connection on "…"` ([ADR 0021](0021-effects-in-the-dsl.md)) | an address | where the service sends |
| `do sqs send any m on orders`, `expect sqs send on shipments` ([ADR 0038](0038-imitated-infrastructure-in-the-dsl.md)) | a queue | where a message goes |
| `do sqs deliver m on orders` (ADR 0038) | a queue | where a message comes from |
| `expect event on s`, `expect end on s` ([ADR 0034](0034-graphql-subscriptions-in-the-dsl.md)) | a subscription | what an event arrives on |
| `imitate sqs on "sqs.test:80"` (ADR 0038) | an address | where the imitation listens |

`on` reads correctly only for the subscription. For the first three, the place is a destination, and English
says `to`. A request line names a port, not a service: a file has one `service` block, but [ADR
0017](0017-test-services-that-depend-on-other-services.md), proposed, lets a specification run several
services together, with every action naming the service it is sent to. The open question on addressing
services leans towards `<service>:<port>`, by analogy with `"<host>:<port>"`, and towards `to` for both.

### Commas, `with` and `within`

Outside `do` and `expect` lines, a comma separates the items of a list: list elements, object fields, an
action's arguments. On those lines it separates fields too, but what comes between a line's head and its
first field depends on the line:

| Line | Before the first field |
|---|---|
| `do http POST "/x" on api with body {…}`, `do sqs send any m on orders with body p, group g` | `with` |
| `expect http POST "/events" on "hooks.test:80" with body {…}`, `expect sqs send on shipments with body s` | `with`, as an effect line mirrors a `do` line (ADR 0039) |
| `expect connection on "…", contents v`, `expect file created at "/p", contents v` (ADR 0021) | `,` |
| `expect event on s, data {…}` (ADR 0034) | `,` |
| `expect status 200, body {…}`, `expect data {…}, errors […]`, `expect deleted true` | nothing: these lines have no head |

Whether a line takes `with` depends on whether it mirrors a `do` line, which the line itself does not
show. A line with no head checks what came back from the action's `do` line, a response or a dependency
operation's result, and is known as such only by its place: the first `expect` line after the `do` line
(ADR 0038), or an `expect` line outside every action ("every response"). 126 of the corpus's `expect` lines
have no head.

`within <duration>` (ADR 0021, 0034) is written as a field, after the others: `expect status 507, body
{"error": "full"}, within 50ms`, `expect event on s, data {…}, within 100ms`. It is not part of what is
expected but when it must have happened, and after a JSON value it ends a line that may span several. For
the first `expect` line of an action it also bounds how long the step may take (ADR 0038).

### Layout

`pbt fmt` breaks a line longer than 100 characters in a fixed order (`docs/language.md`, "Layout"):
`where` to a line of its own, then each condition it joins with `and`; then `within`; then a JSON object one
field on each line, and a `[… for each …]` list its body on a line of its own. A line's fields are never
broken apart, so `status` and `body` stay on the first line while a value inside them breaks; `within`
can end up after a closing brace, `}, within 50ms`; and a rule written on one line after `->` wraps onto
the next, so a run of rules no longer reads one to a line (`canvases.pbt`).

### Rules over every response

[ADR 0028](0028-generate-structured-and-invalid-input.md) added an `expect` line outside every action, which
every response must also meet: `expect status any code where code < 500`, in `fulfilment.pbt`,
`orders.pbt`, `projects.pbt` and `rooms.pbt`. It is a second way to state what an action's own `expect`
lines state. Where every action states its status, as every HTTP action in the corpus does, a `5xx` already
fails the action and the line checks nothing. A response field left out of an `expect` line is not
checked, except GraphQL's `errors`, which is then `[]` (ADR 0032); so where an action leaves the status out,
as every GraphQL action does, the line is what catches a `5xx` whose body matches.

A rule over the whole run, such as "no response is a `5xx`", is what an invariant with "always" or
"never" would state, in the open question on rules over the whole run.

### Binding a name

A name is bound in one of three ways, each saying where its value comes from: an action's argument,
`x from <random>`, which pbt draws; `for each x in …`, each element of a collection; and `any x`, a value
something else picks. `any` does two jobs:

- **It matches a value and names it**: `body {"id": any id, "balance": 0} where id > 0`, and in text,
  `expect file created at "/data/{any name}"`. Something is unknown, one value matches, and `where` can
  constrain it.
- **It names a thing the step creates**: `do sqs send any m on orders` ([ADR
  0038](0038-imitated-infrastructure-in-the-dsl.md), option 4d), the message pbt sends; and
  `expect subscription any s` (ADR 0034), the subscription the response opens. Nothing is matched and
  nothing can be constrained, and `send any m` reads as sending some message, drawn at random.

### `where`

`where` does two jobs. After an `expect` line it is a condition the line must meet, on what the line
bound: `expect status 201, body {"id": any id} where id > 0`, which fails the action when it does not hold.
After `for each … in` it filters ([ADR 0019](0019-check-invariants-after-every-action.md)):
`for each s in listening where listening[s] = room` skips the elements for which it does not hold. With
`for each` blocks around `expect` lines, the two stand a line apart.

### `do close`

Every `do` line names what it acts on, then what it does: `do http GET …`, `do graphql """…"""`,
`do sqs send …`, `do clock advance …` ([ADR 0039](0039-mark-an-action-s-stimulus-with-do.md)). The one
exception is `do close s`, which ends a GraphQL subscription (ADR 0034, ADR 0039 option 4b): its first
word is the operation, and the protocol it belongs to is not named.

### Header patterns

An object in a pattern matches an object with exactly those fields, unless it ends with `...`
([ADR 0015](0015-syntax-of-the-dsl-version-2.md)). A response's `headers` (HTTP, and GraphQL's, which are
HTTP's) is an object too, but lists the headers that must be present and allows any others, without `...`.
[ADR 0031](0031-imitated-dependencies-in-the-dsl.md), proposed, gives the reason for its own header
patterns: every HTTP client and server adds headers of its own, such as `Date` and `Content-Length`. The
same braces then mean two things by the field they follow. No corpus specification checks a response's
headers.

### How many effects a line matches

A file line and an HTTP line to a written-out destination match exactly one effect each (ADR 0021): two
notifications are two lines, and a second notification nobody expected is an `effect` violation. A line for a
call to an imitated dependency matches every call it describes ([ADR
0038](0038-imitated-infrastructure-in-the-dsl.md) option 6b, as [ADR
0031](0031-imitated-dependencies-in-the-dsl.md) proposes for its call lines), so that a call and its retry are
one line. The lines look alike, and count differently by what they are sent to.

The reason is retries. A call to a dependency may fail, once faults are imitated, and the service should
then try again, as often as it needs; a specification cannot say how often, and states instead that the
service tried, and what the dependency holds afterwards. A written-out destination is always answered
`204`, and a file is a net change, so neither is ever retried: there, a second equal effect is a bug.
What differs is whether an attempt failed, not what the line is sent to. Without faults no call fails,
and a service that sends the same shipment twice in one step passes today.

### A dependency's resources

A request goes to a port named with its service, `to kv_store.api` (decision 5), and an expression reads a
dependency's resource named with its dependency, `sqs.shipments` (ADR 0038). A line that sends a message to
a queue or delivers one from it names the queue alone, `on orders`, since the head already names the
dependency: `do <dependency> <operation> …` (ADR 0038). The first word after `do` is then a protocol on a
request line, `do http …`, and a dependency's name on a line for a dependency, `do sqs …`; they look alike
only because the corpus's one dependency is called after its imitation, `dependency sqs { imitate sqs … }`.

## Options considered

1. **Operations on values.**
   - (a) **`as` for every operation**: `store as count`, `v as json`. Reads well for conversions and badly
     for computations, and has no place for a second input such as hmac's key.
   - (b) **`<operation> of <value>`, with `with <name> <value>` for further inputs**: `count of store`,
     `unix seconds of (now + ttl)`, `hmac sha256 of payload with key secret`. Extends `sum of`, `one of`
     and `list of`, and the `with` of `do` lines. But user-defined operations with several arguments do
     not fit it, and would be calls.
   - (c) **A function call for every operation**: `count(store)`, `unix_seconds(now + ttl)`,
     `json(events[e])`, `hmac_sha256(secret, payload)`, `sum(balances[k] for each k in balances)`. The
     form every programmer knows, the form user-defined operations will take, and the form of a step.
     A call brackets its arguments, so no precedence rule is needed. ADR 0020's objection is met by naming
     an operation after its result: `unix_seconds(t)` reads as "the Unix seconds of `t`". A call has no
     reverse in a pattern; that is decided with bindings (below).
2. **A condition on every element.**
   - (a) Kept as it is, `<condition> for each k in x`, with the loosest precedence.
   - (b) `all(<condition> for each k in x)` inside an expression, and a trailing `for each` that repeats a
     line, so an invariant line keeps the short form as a line repeated for each element. The same
     condition is then written two ways, by where it stands: bare in an invariant, `all(…)` in a rule.
   - (c) **`all(<condition> for each k in x)` wherever a condition is**, an invariant included. ADR 0019
     rejected `all(…)` with a lambda; this one has none.
3. **Repeating `expect` and `afterwards` lines.**
   - (a) Kept as it is: a trailing `for each` on the line. One line, but the same words as the argument form
     of `[…]`, `sum(…)` and `all(…)`, in the same place at the end, and easily read as part of the line's
     last clause.
   - (b) `all(…)` around the lines. Wrong for both: `all` is a condition, which an effect line is not, and
     which counts equal expectations once where an effect line counts each; and it suggests that
     any condition can follow `afterwards`.
   - (c) **A block, `for each k in x [if …] { … }`**, before the lines it repeats. The braces show what
     repeats, as they show what a rule covers, and several lines share one binding. Three lines where one
     did.
4. **The preposition before a place.**
   - (a) `on` everywhere, as now. One word, which reads wrongly for most lines.
   - (b) **The preposition that says what the place is to the line**: `to` a destination, `from` a source,
     `on` a channel, `at` an address something listens at, as `layer "." at "/sut"` already does.
5. **Naming the service a request goes to.**
   - (a) The port alone, `to api`, while a file has one service, and qualified when it has several. Short,
     but two forms, and adding a service changes every request line.
   - (b) `to kv_store:api`, like an address. But `"host:port"` is text, an address the specification does
     not declare, and `:` would be used nowhere else outside text.
   - (c) **`to kv_store.api`, always.** `.` already reaches a part of something declared, as in
     `sqs.shipments`, and a declared destination stays visibly unlike a literal address.
6. **What comes between a head and its fields.**
   - (a) As now: `with` on `do` lines and the effect lines that mirror them, `,` on other effect lines.
   - (b) `,` everywhere, `do http POST "/x" to accounts.api, body {…}`. Loses `with body`, which reads well
     and which ADR 0012 chose.
   - (c) **`with` after every head, and a comma only between items.**
7. **Where `within` goes.**
   - (a) A field, as now, after the others.
   - (b) A clause of its own after the fields, without a comma, as `where` is. Separates what is expected
     from when, but follows a JSON value that may span lines.
   - (c) **A clause of its own after the head, before `with`.** It stays separate from the fields and is
     never lost after a long value.
8. **Lines with no head.**
   - (a) Kept, with `within` right after `expect`: `expect within 50ms status 507, body {…}`. Short, but
     two kinds of `expect` line, and the response line still known by its place.
   - (b) **A head, `response`, for what came back from the action's `do` line**:
     `expect response within 50ms with status 507, body {…}`. One form for every `expect` line, at two
     words on the language's most common line. One word, not `response` for a protocol and `result` for
     a dependency, since which part of pbt produced the value is not the reader's concern; `response`
     reads as what a service answers to a request, and to a delivery, by deleting the message or not.
9. **Breaking a long line.**
   - (a) As now: a fixed order of places to break.
   - (b) **As formatters break a call** (Prettier, rustfmt, Black): a list is on one line, or one item on
     each line, and a line too long breaks its outermost list first. The fields after `with` are a line's
     arguments. One rule for every list in the language.
10. **A single field whose value is an object or a list.**
    - (a) Hugged, as Prettier hugs a call's only object argument: `with body {` on the head's line, and the
      object broken below. A line and a level of indentation saved on the most common long line, at the
      cost of an exception.
    - (b) **The strict break**: the field on a line of its own, and its value broken below it if it is
      still too long. No exception, and the field's name stays visible; often the value then fits.
11. **The rule over every response.**
    - (a) Kept, as `expect response with …` outside every action. Two ways to state an expectation.
    - (b) Removed, and a `status` left out means below 500, in every protocol, as a left-out `errors` means
      `[]`. No gap, but a left-out field then means something other than "not checked", which a reader has
      to know.
    - (c) **Removed, and a left-out `status` stays unchecked.** A specification that cares states the
      status; a rule over every response waits for invariants that can say "always" or "never".
12. **Binding a name.**
    - (a) A sigil for every name a line binds, `?`: `{"id": ?id}`, `do sqs send ?m to sqs.orders`. One
      binder, and binding visibly unlike use, but a symbol in a language of words.
    - (b) **`new` for a thing the step creates, and `any` for a value matched**:
      `do sqs send new m to sqs.orders`, `expect response with subscription new s`, and
      `body {"id": any id}` as now. Each word says what is true of the name, and `send new m` beside
      `deliver m` shows which line creates the message. `new` would be wrong for a value: a total is not
      new.
    - (c) A bare name in a slot that binds, `do sqs send m to sqs.orders`. Then `send m` binds where
      `deliver m` reads, in the same place on the line; ADR 0038 rejected it for that.
    - (d) `any` for both, as now.
    - (e) `as`, which decision 1c frees: `do sqs send to sqs.orders with body p as m` reads as the body sent
      as `m`.
13. **An operation's arguments.** Every built-in takes one, except `hmac_sha256(key, text)` (ADR 0031), whose
    two are both text; a kept case's steps (ADR 0022) take several, often literals.
    - (a) **Positional**: `hmac_sha256(secret, payload)`. The form every programmer knows, and one form for
      every call. A reader of a call with several arguments must know their order.
    - (b) Named, `name value` as the fields after `with` are: `count(of store)`. Noise on every call with one
      argument.
    - (c) Positional, with names allowed, as in Python and Kotlin. Two ways to write one call.
    - (d) Positional with one argument, named with several: `count(store)`,
      `hmac_sha256(key secret, text payload)`. Names where they help, but a call's form then depends on its
      arity, and a user-defined operation passed names that match its parameters repeats them.
14. **Filtering the elements of `for each`.**
    - (a) `where`, as now, for both jobs.
    - (b) **`if`**, as Python's comprehensions filter, `[x for x in xs if c]`, and `where` only for a
      condition a line must meet. A reader of Python reads it at once.
    - (c) `such that`. Exact, and two words.
15. **Ending a subscription.**
    - (a) `do close s`, as now. Short, and the only `do` line that does not start with what it acts on.
    - (b) **`do graphql close s`**: the protocol, then its operation, as every other `do` line is. A
      protocol other than GraphQL with subscriptions has its own `close`.
16. **A headers pattern.**
    - (a) Open, as now: the headers listed must be present, others are allowed.
    - (b) **As every object in a pattern is**: exactly those headers, unless it ends with `...`. One rule
      for braces in a pattern. Almost every headers pattern will end with `...`, since a server sends
      headers of its own; the `...` then says so where it is written.
17. **How many effects a line matches.**
    - (a) As now: one for a file or a written-out destination, every call described for a dependency. Two
      meanings for lines that look alike, by which part of pbt answers them.
    - (b) **One effect for every line, where a call and its retries are one effect.** A retry is a call
      equal to one before it, made after an attempt the service saw fail. pbt knows which attempts
      failed, since it made them fail. A call that succeeded and is made again is a second effect.
    - (c) One effect by default, and a modifier, `at least once`, on a line that allows more. The count
      is on the line, but once faults come nearly every line for a dependency needs it.
18. **Naming a dependency's resource on a line.**
    - (a) As now: the queue alone, `to orders`, and the dependency's name at the head. The only place
      after `to` that is not qualified, and `.` then names a resource in an expression only.
    - (b) **`<dependency>.<resource>` after `to` and `from`, and the imitation at the head**, as the
      protocol is on a request line: `do sqs send new m to sqs.orders`. Every line is then
      `do <protocol or imitation> <operation> … to <declared thing>.<part>`: the head says how pbt speaks,
      the place says to what. `.` always names a part of something declared, a place after `to` and
      `from` and what it holds in an expression. Two dependencies imitated by one imitation,
      `dependency billing { imitate sqs … }` beside another, need no new rule. In the corpus the
      dependency and its imitation share a name, so it reads `sqs … sqs.orders`.

## Decision

1c, 2c, 3c, 4b, 5c, 6c, 7c, 8b, 9b, 10b, 11c, 12b, 13a, 14b, 15b, 16b, 17b and 18b, if accepted. This amends
ADR 0019's `sum of` and its condition on every element, ADR 0020's `as`, the trailing `for each` on effect
lines (ADR 0034) and `afterwards` lines (ADR 0038), the request line's `on <port>` (ADRs 0012 and 0039), the
effect line's `on "<host>:<port>"` (ADR 0021), and the `on` of ADR 0038's queue operations and `imitate` line;
and the form of every `expect` line: the response line (ADRs 0012, 0032, 0033), effect lines (ADR 0021), event
lines (ADR 0034), result lines (ADR 0038), and `within` (ADRs 0021, 0034); the layout `pbt fmt` writes; ADR
0028's `expect` line outside every action; and `any` for a handle, in ADR 0034's subscriptions and ADR 0038's
sends; and `where` as the filter of `for each` (ADR 0019 and later records); `do close` (ADR 0039); and the
open headers pattern (`docs/language.md`, since ADR 0033's implementation); and the dependency's line that
matches every call it describes (ADR 0038); and the head and the resource of ADR 0038's lines for a
dependency.

### Operations on values are function calls

- **Every operation on values is written `<name>(<argument>, …)`**, built in or, later, defined by the
  specification. There is no other form for applying an operation.
- **`count(x)`** is unchanged.
- **`seconds(d)`** is the integer number of seconds of the duration `d`, and **`unix_seconds(t)`** the
  integer number of seconds since the Unix epoch of the time `t`, in place of `d as seconds` and
  `t as unix seconds`. Their meaning is ADR 0020's: a value that is not a whole number of seconds is a
  mistake in the specification, and a time or a duration in a JSON value, a path or interpolated text
  needs one of them. Later forms, such as milliseconds or ISO 8601 text, are further functions.
- **`sum(<integer> for each k in x)`** adds the integers, in place of `sum of <integer> for each k in x`.
  Its argument is written as the list form `[<expr> for each k in x]` is, with the same filter:
  `sum(balances[k] for each k in balances if k != id)`. The parentheses end the sum, so
  `sum(width[n] * height[n] for each n in width) + w * h > 4194304` says what it means.
- **`all(<condition> for each k in x)`** holds when the condition holds for every key, element or list
  element, with the same filter, in place of `<condition> for each k in x`. It is written so wherever a
  condition is: an invariant, a rule, an expectation. `all` of nothing holds.
- **`<expr> for each k in x [if …]`** is the one argument form, written inside `[…]`, `sum(…)` and
  `all(…)` and nowhere else in an expression. The brackets show what it covers, so ADR 0019's rule that
  `for each` binds most loosely goes away, and so does its rule that the collection after `in` is a name
  without operators.
- **`for each k in x [if …] { … }` repeats the lines in its braces** once for each key, element or list
  element that meets the condition, with it bound to `k` in those lines. It holds `expect` and `afterwards`
  lines, and stands wherever they may: in an action, or in a rule's block. Its meaning is that of ADR
  0019's and later records' trailing `for each`, which is no longer a form: each repeated `expect` line
  is matched as a line written out would be, and each `afterwards` line sets its own part of the state.
- **`if <condition>` filters** the elements of `for each`, in every form: `[…]`, `sum(…)`, `all(…)` and a
  block. **`where`** is only a condition a line must meet, after an `expect` line, on what it bound.
  `where` after `for each … in` is reported with a message that names `if`.
- **`as` is no longer a keyword**, and `sum of` and the bare condition on every element no longer forms.
  The parser reports each with a message that names the new form.
- **A built-in's name stays free** for a state, an argument or a bound value, as ADR 0020 kept `seconds`
  free: a name followed by `(` is a call.
- **Arguments are positional**, separated by commas, in the order the operation declares them:
  `hmac_sha256(secret, payload)`, the key first. This is the simplest rule for now; names may be added later,
  if user-defined operations or kept cases need them.
- ADR 0031's `json(v)` and `hmac_sha256(key, text)` already take this form.

### A place is introduced by what it is to the line

- **`to`** a destination:
  - `do <protocol> <head> to <service>.<port> [with …]`, a request to the service, as `on <port>` was.
    The port is always qualified by the name of its `service` block, also in a file with one service.
    Inside the `service` block, a port is still named alone, as in `command = [… "{api}"]`.
  - `expect http <METHOD> <path> to "<host>:<port>" [with …]` and `expect connection to "<host>:<port>"`,
    where the service sends.
  - `do sqs send new <message> to <dependency>.<queue> …` and `expect sqs send to <dependency>.<queue> …`.
- **`from`** a source: `do sqs deliver <message> from <dependency>.<queue>`.
- **`on`** a channel: `expect event on <handle>` and `expect end on <handle>`, unchanged.
- **`at`** an address something listens at: `imitate <imitation> at "<host>:<port>"`.
- A later operation of a dependency, or of the clock, takes the word that fits it by the same rule.
- The parser reports `on` where another word belongs, with a message that names it.
- **A dependency's resource is named with its dependency** after `to` and `from`, as a service's port is:
  `to sqs.orders`. The word after `do` on a dependency's line names its imitation, `do sqs send …`, as it
  names the protocol on a request line; the dependency is the one the place names, and must be imitated
  by it. An effect line mirrors this: `expect sqs send to sqs.shipments …`. `<dependency>.<resource>` in an
  expression is unchanged, and reads what the resource holds.

### Every effect line matches one effect

- **An effect line matches exactly one effect**, whatever it is sent to: a file, a written-out
  destination, an imitated dependency or a subscription. Two equal effects need two lines, or a
  `for each` block over two elements.
- **A call and its retries are one effect.** A retry is a call equal to an earlier one of the same step,
  made after the service saw that attempt fail: an error answer, no answer, or a connection refused or
  closed. Which attempts failed is known to pbt, which made them fail. A call equal to one that succeeded
  is a second effect.
- What equal means, for a protocol or an imitation, is declared with its fields, as which fields a line
  checks is.
- Until faults are imitated, no call fails, and this is exactly one call for every line.

### A headers pattern is an object pattern

- **A `headers` pattern matches as any object in a pattern does**: exactly the headers it lists, unless it
  ends with `...`, as in `headers {"Location": "/orders/{any id}", ...}`. Names are still matched without
  regard to case, and values are text patterns, as now. This holds wherever headers are matched: a
  response's, and, if ADR 0031 is accepted, a call's to an imitation.
- Headers sent, after `with headers`, are unchanged: they are added to those the framework sends.

### `do graphql close`

- **`do graphql close <handle>`** ends a subscription, in place of `do close <handle>`, with ADR 0034's
  meaning. It has no `to`: the handle is the subscription's, and so is its connection. `do close` is
  reported with a message that names the new form.

### Every `expect` line has a head

- **`expect <head> [within <duration>] [with <field> <value>, …] [where <condition>]`** is every `expect`
  line. A `do` line is `do <head> [with <field> <value>, …]`. A comma separates only the items of a list:
  fields, arguments, list elements and object fields.
- **`expect response`** checks what came back from the action's `do` line: a response's fields, such as
  `status` and `body` or `data` and `errors`, or the result fields of a dependency's operation, such as
  `deleted`. Its fields and their meaning are unchanged. An action, or a rule, has at most one, and its
  head, not its place, says what it checks: lines in a rule's block may come in any order.
- **Effect lines** keep their heads and take `with` before their fields:
  `expect connection to "<host>:<port>" with contents <value>`,
  `expect file created at <path> with contents <value>`, `expect event on <handle> with data <pattern>`,
  `expect end on <handle> with errors <pattern>`. Those that mirror a `do` line already do.
- **`within <duration>`** comes after the head and before `with`, and means what it does now: on an effect
  line, the time by which the effect must have happened; on `expect response`, the time by which the
  response must have come, which also bounds how long the step may take.
- `response` is a keyword after `expect`, so it may still name a state or a bound value.

### No rule over every response

- **An `expect` line stands only in an action.** `pbt check` reports one outside every action, with a
  message that says to state the status in the actions.
- **A response field left out of `expect response` is not checked**, as now: HTTP's and GraphQL's
  `status` included. Only GraphQL's `errors` has a value when left out, `[]`.
- A specification of a GraphQL service that must not answer with a `5xx` states the status in its
  response lines, `status 200`, until an invariant can state it once.

### `new` names what a step creates

- **`new <name>`** binds a name to a thing the step creates and pbt keeps track of, a handle: the message a
  send creates, `do sqs send new m to sqs.orders with body placement`, and the subscription a response opens,
  `expect response within 100ms with subscription new s`. It stands where the protocol or the imitation
  declares a handle, and nowhere else. The name must not already be defined, and is used as `any`'s are,
  in `afterwards` lines, as in `afterwards listening[s] becomes room`.
- **`any <name>`** stays for a value matched in what the service sent: in a response's or a result's
  patterns, an effect's path, body or contents, and text with `{any <name>}`. `where` constrains it, as
  now. `any` in a handle's place, and `new` in a pattern, are reported by `pbt check`, with the word that
  belongs there.
- Every name is then bound in one of four ways, each by where its value comes from: `x from …`, drawn by
  pbt; `for each x in …`, each element; `any x`, matched; `new x`, created by the step.

### A long line breaks as a call does

- **A list is on one line, or has one item on each line**: an operation's or an action's arguments, the
  fields after `with`, an object's fields and a list's elements. `pbt fmt` keeps a line whole when it fits
  in 100 characters. Otherwise it breaks the line's outermost list, and then, in turn, each item still too
  long.
- **The fields after `with`** go one on each line, indented one level below the head, which then ends
  with `with`. A comma follows every field but the last: fields have no closing bracket, so a comma after
  the last would read as if the line went on. A list in brackets keeps a comma after its last item when
  broken, as now.
- **The head and `within` are not broken.** A head that is long by itself, such as a GraphQL document in
  `"""…"""`, is written as it is.
- **`where`** moves to a line of its own, at the indentation of the head, whenever the line breaks, and
  each condition it joins with `and` to one more line if it is still too long.
- **A single field is broken like several**: on a line of its own, its value broken below it only if it is
  still too long.
- **A rule written on one line after `->`** that does not fit becomes a block, `-> { … }`, so a rule is
  one line or a block.

```text
when name not in width -> {
  expect response within 50ms with
    status 404,
    body {"error": "not_found"}
}

expect http POST "/capture" to "analytics.test:80" within 50ms with
  body {"event": "canvas_created", "name": name}

do http POST "/transfers" to accounts.api with
  body {
    "from": source,
    "to": target,
    "amount": amount,
    "reference": reference,
  }

expect response with
  status 201,
  body {"id": any id, "balance": 0}
where id > 0 and id not in issued

do graphql """
  query($task: ID!) {
    task(id: $task) { id title done }
  }
""" to projects.api with
  variables {"task": task},
  headers {"Authorization": "Bearer {viewer}"}
```

### In the new syntax

```text
action size() {
  do http GET "/size" to kv_store.api
  expect response with status 200, body "{count(store)}"
}

action create(ttl from ttls) {
  do http POST "/sessions" to sessions.api with body {"ttl": seconds(ttl)}
  expect response with status 201, body {"token": any token, "expires_at": unix_seconds(now + ttl)}
  …
}

invariant no_negative_balance {
  all(balances[id] >= 0 for each id in balances)
}

invariant balances_add_up {
  sum(balances[id] for each id in balances) = net
}

action placement(m from one of placed_order) {
  do sqs deliver m from sqs.orders
  …
  when all(l["sku"] in stock and l["quantity"] <= stock[l["sku"]] for each l in placed_lines[m]) -> {
    expect response with deleted all(s in sqs.shipments for each s in placed_shipments[m])
    for each s in placed_shipments[m] {
      expect sqs send to sqs.shipments with body s, group placed_order[m]
    }
    for each l in placed_lines[m] {
      afterwards stock[l["sku"]] becomes stock[l["sku"]] - l["quantity"]
    }
    …
  }
}

action delete_room(viewer from viewers, room from room_ids) {
  do graphql """ … """ to rooms.api with variables {"room": room}, headers {
    "Authorization": "Bearer {viewer}",
  }
  …
  otherwise                  -> {
    expect response with data {"deleteRoom": true}
    for each s in listening if listening[s] = room {
      expect end on s within 100ms
    }
    afterwards room not in owner
  }
}

action get(name from names, x from coordinates, y from coordinates) {
  do http GET "/canvases/{name}/pixels/{x}/{y}" to canvases.api
  when name not in width                     -> {
    expect response within 50ms with
      status 404,
      body {"error": "not_found"}
  }
  …
  otherwise                                  -> {
    expect response within 50ms with
      status 200,
      body {"colour": colour[name]}
  }
}

action put(key from keys, value from values) {
  do http PUT "/attachments/{key}" to attachments.api with body value
  when key not in store   -> {
    expect response with status 201, body ""
    expect file created at "/data/{any name}" within 100ms with contents value
    expect http POST "/events" to "hooks.test:80" with body {"event": "created", "key": key}
    afterwards files[key] becomes name
  }
  when store[key] = value -> expect response with status 200, body ""
  …
}

action place(placement from placed) {
  do sqs send new m to sqs.orders with body placement
  afterwards placed_order[m] becomes placement["order"]
  …
}

dependency sqs {
  imitate sqs at "sqs.test:80"
  …
}
```

### Not decided here

- **Aligning `->`.** `pbt fmt` aligns the `->` of a run of rules, as now, so one long condition pads every
  other rule's, as in `canvases.pbt`. A long condition is better given a name, which the open questions on
  naming values and named conditions are about, than laid out differently.
- **How a step of a kept case is written**, for ADR 0022. It may be a call, or marked as a step,
  `step deposit(…)`, to set it apart from an operation on values; and its arguments may be positional, as
  an operation's are, or named, as ADR 0022 writes them, `id 1, amount 1`.
- **User-defined operations**: whether and how a specification defines one.
- **Where a protocol's settings are given**: in the `service` block, `protocol <name> for <port> { … }`,
  as [ADR 0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md), proposed, decides.
- **Reading a value from the wire through an operation**, as ADR 0020 meant `any expires as unix seconds`
  to. A binder in an operation's argument, `unix_seconds(any expires)`, would run the operation backwards;
  it is designed when a corpus entry needs it.
- **Several services in one specification** (ADR 0017): only that a request names its service, which
  `to <service>.<port>` does.
- **A clock for each machine**, which ADR 0039 foresees as `do clock … on <port>`: its word and how it
  names the machine are decided with it.

## Consequences

- One form applies any operation to a value, so a reader learns one rule, and an operation added later,
  built in or defined by the specification, takes it without a new design.
- The precedence rules for `as`, for the end of `sum of` and for `for each` go away: what an operation
  covers is in its brackets.
- `for each` is the argument form inside brackets, or the head of a block that repeats lines. Where it
  stands says which, and nothing follows a line to change what it means.
- `ttl as seconds` read slightly more like English than `seconds(ttl)` does, an invariant over every
  element gains `all(…)`, and a repeated line takes three lines.
- Every line that acts on a place says what the place is to it, and a request line names its service, so a
  second service needs no change to the lines that exist.
- Every request line grows by the service's name: 51 in the corpus.
- Every `expect` line reads the same way, head first, and says what it checks; what a line is no longer
  depends on its place. A response line grows by `response with`: 126 in the corpus.
- A comma means one thing, the next item of a list.
- Every effect line means one effect, so a reader counts lines to count effects, and a service that sends
  the same message twice in a step is caught, as one that notifies twice already is. Retries after a
  failure stay one effect, so specifications do not change when faults come. A retry storm after real
  failures is still one effect, as the open question on bounding the number of calls says.
- Braces in a pattern mean one thing, whatever field they follow; a headers pattern gains `...`.
- `where` means one thing, a condition a line must meet; `if` filters, as it does in Python.
- This settles the open question on addressing services, which is removed from `docs/open-questions.md`
  when the record is accepted, apart from whether port names stay in the `service` block, which belongs
  to naming values.
- A name's binder says where its value comes from, and a handle reads as the thing a line creates. The
  corpus changes in `fulfilment.pbt` (four sends) and `rooms.pbt` (one subscription).
- An expectation is stated in one place, its action. In `projects.pbt` and `rooms.pbt`, a GraphQL response
  with a `5xx` status and the body an action expects now passes, until they state the status or an
  invariant can.
- One layout rule covers every list, so a reader sees a line's fields as its structure, and a later form
  with a list, such as a user-defined operation, is laid out without a new rule. A broken line takes a line
  more for its head, and a broken single field one more for its name.
- Corpus specifications change mechanically, in the same change as the parser: `sessions.pbt` (four
  conversions and an invariant), `accounts.pbt` (an invariant and a sum), `canvases.pbt` and `orders.pbt` (a
  sum each), `projects.pbt` (an invariant), `fulfilment.pbt` (a rule's condition, two expectations and four
  repeated lines) and `rooms.pbt` (three repeated lines, filtered with `if`, and `do graphql close`); and in
  every file, the prepositions of the request lines, five effect lines to an address, nine queue lines, which
  also gain their dependency's name, and the `imitate` line; every response and result line; the file,
  connection and event lines; and every `within`. `fulfilment.pbt`, `orders.pbt`, `projects.pbt` and
  `rooms.pbt` lose their line outside every action.
- `docs/language.md` is updated in the same change. ADRs 0012, 0019, 0020, 0021, 0028, 0034, 0038 and 0039
  keep their old forms, as they are immutable; their status lines note this amendment once it is accepted.
