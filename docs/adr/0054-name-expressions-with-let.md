# 0054. Name expressions with `let`

- **Status:** Accepted
- **Date:** 2026-11-24
- **Deciders:** project owner
- **Related:** [0011](0011-form-of-the-dsl-and-its-model-language.md), [0012](0012-syntax-of-the-dsl-version-1.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [0019](0019-check-invariants-after-every-action.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md), [0033](0033-graphql-in-the-dsl.md),
  [0040](0040-make-the-dsl-s-syntax-consistent.md), [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md);
  open questions "Naming values", "Named conditions" and "Values that depend on the state"

## Context

Many lines and actions in the corpus are long, mostly because the specification cannot give anything a
name. The model language has states, `random` definitions, arguments and names bound with
`any`, but no way to name an expression, so every use writes it out in full.
[ADR 0040](0040-make-the-dsl-s-syntax-consistent.md) expected user-defined operations, written as calls,
and said a long condition "is better given a name" than laid out differently.

When this record was written, only 12 lines of code in the corpus's ten specifications were over 100
characters, because `pbt fmt` breaks the rest one field
on each line (ADR 0040). Length mostly shows as height: a response that repeats a record
takes eight lines, a rule repeated for a second condition five. What makes them long or tall, by kind:

| Kind | Example | How often |
|---|---|---|
| A path into the state, repeated | `orders[placed_order[m]]` in `fulfilment.pbt`; `tasks[task]["project"]` in `projects.pbt`; `orders[id][…]` in `shop.pbt`'s `cancel` | 5, 12 and 12 times |
| An update that reads its own target | `afterwards stock[orders[id]["sku"]]["available"] becomes stock[orders[id]["sku"]]["available"] + orders[id]["quantity"]` (123 characters) | 16 lines |
| A value computed from the arguments, repeated | `quantity * stock[sku]["price"]` in `shop.pbt`'s `place` | 4 times in one action |
| A condition repeated across actions | `project not in owner or owner[project] != viewer` (`projects.pbt`); `room not in owner` with `owner[room] != viewer` (`rooms.pbt`) | in 12 of their actions |
| A record repeated across rules | the task in `projects.pbt`'s `add_task`, the order in `shop.pbt`'s `place` (body and state) | 3 and 2 times |
| A request part repeated across actions | `headers {"Authorization": "Bearer {viewer}"}` | 17 actions |
| A pattern repeated across rules | `errors [{"path": ["post"], "extensions": {"code": "NOT_FOUND"}, ...}]` in `rooms.pbt` and `projects.pbt` | 12 times |
| A declaration that is long in itself | `action add_task_invalid(viewer from viewers, …)`; `fulfilment.pbt`'s `any_placement`; `shop.pbt`'s `command` | a few |

Long conditions also widen every rule of their action, since `pbt fmt` aligns the `->` of a run of rules:
`fulfilment.pbt`'s `placement` pads four rules to 101 characters for one condition.

Length is the symptom. The cost is in reading:

- A reviewer has to check that copies are the same: that each of `projects.pbt`'s five ownership checks
  is the same check, and that the order `shop.pbt`'s `place` returns is the order it stores.
- A rule the specification relies on is stated nowhere. In `rooms.pbt`, a room the viewer does not own
  looks like a room that does not exist, in four actions, and nothing says so.
- Copies drift when an agent edits some of them.
- [ADR 0031](0031-imitated-dependencies-in-the-dsl.md)'s worked example writes a deposit's id out five
  times in one action, and a webhook secret twice.

Against naming, the open question "Named conditions" records a reason to keep things inline: an agent
writes most specifications, so repetition costs nothing to write, and an action that holds everything it
needs can be read without the rest of the file. A name helps only where it states a rule, saves the
reviewer comparing copies, or stops copies drifting. Values the service sends should stay where the
reviewer sees them.

Some of the length needs no new language. `shop.pbt`'s `cancel` could already answer with
`{...orders[id], "status": "cancelled"}` instead of six fields, and `rooms.pbt` could join its two
rules with the same answer with `or`, as `projects.pbt` does.

## Options considered

1. **What can be named.**
   - (a) **Values only, as constants and local values** (`let`). Covers the repeated paths, computed
     values and records, and a condition repeated within one action. A condition or a request part
     repeated across actions differs by the action's arguments (the viewer, the project), so without
     parameters it is named once in each action, not once in the file.
   - (b) **Separate constructs for each job**: a constant or local value, a named condition
     (`predicate owns(viewer, project) = …`), and a function. Each is simple, but three keywords for one
     idea, and the line between "a condition" and "a value" is one the type checker already draws.
   - (c) **One construct, with two forms: `let <name> = <expression>` and `let <name>(<parameter>, …) =
     <expression>`.** A name with parameters is an operation, called as built-in ones are (`count(x)`,
     ADR 0040). But `let` then means two things: a name for a value, and a declaration of an operation
     that is not a value.
   - (d) **One construct, `let <name> = <value>`, and functions are values**, written with their
     parameters and body, as in `(viewer, room) { room in owner and owner[room] == viewer }`. One rule
     covers constants, local values, conditions and operations: `let` names a value. It brings a new kind
     of value, with its own types and limits (a function cannot be sent, kept in the state or compared),
     and the questions in option 7.
   - (e) **Textual macros**, expanded before parsing. Expand anything, including half a line, so a reader
     cannot know what a use means without expanding it, and errors point inside the expansion.
2. **What a name means.**
   - (a) **By value**: the expression is evaluated where it is declared, once. `let order =
     orders[placed_order[m]]` at the top of `fulfilment.pbt`'s `placement` is then a mistake in every test
     case where the order is not yet in `orders`, though the rules that read it are not chosen then.
     Declarations would have to move into the rules, and be repeated there.
   - (b) **By name**: the name stands for its expression, which is evaluated where the name is used.
     The model language has no effects, and every expression reads the state before the action, so this
     gives the same values as (a) wherever (a) gives one, and none of its spurious failures. A reader can
     replace the name by its expression and get the same specification, which is the whole explanation.
3. **Shortening `afterwards`.** An update that reads its own target writes the target twice.
   - (a) **A target always starts with the state's own name; names stand in its keys and on the
     right.** `let sku = orders[id]["sku"]` makes the 123-character line `afterwards stock[sku]["available"]
     becomes stock[sku]["available"] + order["quantity"]`. The target is still written twice, but short,
     because what made it long was its keys. A name is a value wherever it stands, and every `afterwards`
     line shows which state it changes.
   - (b) **Update forms**: `afterwards x increases by e`, `decreases by e`. Short and readable, but only
     for arithmetic, and a second way to state what `becomes` states.
   - (c) **A name whose expression is a place can be an `afterwards` target**, as in `let item =
     stock[sku]` and `afterwards item["available"] becomes item["available"] + q`. By substitution it is
     the line written out, but a reader must learn a second kind of name, one whose expression happens to
     be a state, a map's entry or a field of one, which alone may stand on the left. And an `afterwards`
     line no longer says which state it changes: a reader scanning an action for what it changes has to
     look up every target.
4. **Names for patterns.** The repeated `errors [{… "NOT_FOUND" …}, ...]` is a pattern, not a value: it
   ends with `...`.
   - (a) **Values only.** A name is a value wherever it stands, so it can be explained in one sentence.
     The wire's shape stays at every use, as the open question asks, and so does the repetition.
   - (b) **An expression may contain `...`, and is then a pattern**, usable only where a pattern is.
     It removes the repetition, but makes a second kind of name, with a rule of its own for where it may
     stand, and hides what the service sends behind a name.
   - (c) **`any` too.** A name used in a rule could then bind names the rule never shows.
5. **Where names are declared, and what they see.**
   - (a) **At the top level only.** Every name is visible everywhere, but without parameters it can read
     only the state, so a local value such as an action's `order` could not be named at all.
   - (b) **At the top level, and in an action or a block of one.** A name declared in an action covers
     the lines after it in its block: in the action, its rules' conditions and blocks; in a rule's or a
     `for each` block, the rest of that block. It sees what is in scope where it is declared: the
     arguments, the names the response bound, and the element of a `for each`. A top-level name sees the
     state, `now`, infrastructure (`sqs.shipments`) and other top-level names.
6. **The word.**
   - (a) **`let`**, in the shape of `state` and `random` declarations, as in mathematics' "let x be …".
     A name never changes its value.
   - (b) **`define`** or **`def`**: the same shape with a longer or more programmer-like word.
   - (c) **`const`**: reads as a constant, which a local value that differs with the action's arguments
     is not.
7. **How a function would be written**, if 1(d) is taken. Its parameters are a list in parentheses, as an
   action's and a call's are; the question is what separates them from the body.
   - (a) **`(viewer, room) -> <expression>`**, as in mathematics' `x ↦ e` and many languages' lambdas.
     But `->` already ends a rule's condition, and `when (ok) -> expect …` would then read either as a
     rule or as a function of `ok`. The body also runs to the end of the value, like `where`'s condition,
     so a reader has to find where it ends.
   - (b) **`(viewer, room) => <expression>`**, as in JavaScript, C# and Scala. No ambiguity, but a second
     arrow beside `->` with a different meaning, and the same open end.
   - (c) **`(viewer, room) { <expression> }`**, the shape of an action's declaration without its keyword
     and name. The braces show where the body ends, and `{` after a `)` starts nothing else in the
     language. A body that is an object takes two braces: `(viewer) { {"Authorization": …} }`.
   - (d) **A keyword**, `fn (viewer, room) <expression>`. A word the language does not otherwise need.
8. **The symbol that gives a value.** `let visible = room in owner and owner[room] = viewer` has `=`
   twice, with two meanings: giving a name its value, and comparing.
   [ADR 0012](0012-syntax-of-the-dsl-version-1.md) made `=` always mean "is equal to", reading a
   definition as equal by definition, so that `afterwards` lines state what is true rather than instruct;
   that reason is about `afterwards`, which `becomes` now covers, not about definitions.
   - (a) **`=` for both, as now.** Nothing changes, but a reader cannot tell the two apart by the symbol,
     and in a `let` of a condition both stand on one line.
   - (b) **`=` gives a value, `==` compares**, as in most programming languages; `!=` already pairs with
     `==`. Every line that gives something a value keeps its `=`: `let`, `state`, `random` and every
     setting, so there is no question of which lines take which symbol. Every comparison changes (11 in
     the corpus), conditions read as code rather than mathematics, and ADR 0012's rule is reversed.
   - (c) **`:=` gives a value, `=` compares.** `:=` is mathematics' "is defined as" (and Pascal's and
     Go's), ADR 0012's rule stands, and comparisons do not change. But it raises which lines take `:=`:
     `let` only, which gives `random` and `state` another symbol for the same thing; every declaration of a
     name, leaving settings (`image = "…"`) with `=` and lines such as `port api = 8080`, which also name a
     port, on the border; or every line, settings too, which is unusual for configuration and changes every
     block.
9. **Other ways to shorten actions**, considered and not taken here:
   - **Shared rules or action templates**, such as rules every action with a `project` argument gets, or
     an action that extends another. They save the most lines, but an action would no longer say what
     follows from it, and that is the one property every earlier record kept.
   - **Default request parts**, such as headers in the `protocol` block. The header depends on the action's
     `viewer`, so a default would need the action's arguments, which a block outside the action does not
     have. A function would do this with no new rule.
   - **A conditional expression**, for values that depend on the state (the open question "Values that
     depend on the state"). It shortens `projects.pbt`'s `two_projects` from four rules to one, but it
     is a separate decision.
   - **Parameterised `random` definitions**, so that `fulfilment.pbt`'s two kinds of order lines share one
     definition. A `random` definition draws values rather than computing one, so it is a different kind of
     name; its parameters are left to a record of their own.
   - **Layout**: breaking a long parameter list one parameter on each line, as ADR 0040 breaks every other
     list, and a long `list of … with length …` on its modifiers. These shorten the declarations that are
     long in themselves, which no name shortens. They are `pbt fmt`'s rules, decided with ADR 0040's.

## Decision

We will take 1(a), 2(b), 3(a), 4(a), 5(b), 6(a) and 8(b): `let` names a value, at the top level or inside
an action, a name stands for its expression, `=` gives a value and `==` compares. Functions are left out
for now, to see how far names without parameters go (see "Not decided here").

### The rules

- **`let <name> = <expression>`** names a value. At the top level it stands among the `state`, `random`,
  `action` and `invariant` declarations. In an action it is a line after the `do` line, or a line of a
  rule's block or a `for each` block. A use is the name.
- **`=` gives a value; `==` compares.** `=` stands where a line gives a name or a setting its value: `let`,
  `state`, `random`, and the settings of the `service`, `protocol`, `dependency` and platform blocks, as
  now. In expressions, `==` is "is equal to" and `!=` "is not equal to". `pbt check` reports `=` in an
  expression, with the line corrected to `==`. A name keeps its value once given it, and the state
  changes only as `afterwards` lines state.
- **A name stands for its expression.** A use means the expression, evaluated where the use is. Every
  expression in an action reads the state before the action, so a name read in a rule, an `expect` line
  or an `afterwards` line reads that state too.
- **Scope.** A top-level name is visible everywhere, including invariants and `do` lines, and sees only
  states, `now`, infrastructure and other top-level names. A name in an action covers the lines after it
  in its block, and sees what is in scope where it stands. A name declared after the `do` line covers the
  action's `when` conditions.
- **`afterwards` targets name their state.** The left side of an `afterwards` line starts with a
  state's own name, as now; a name may stand in its keys (`stock[sku]`) and anywhere on the right.
- **A name is a value.** Its expression may not contain `...`, `any` or `new`, which only patterns
  have. A name may stand inside a pattern, as any expression may, such as `"id": order["id"]`.
- **Checks.** `pbt check` reports a name that is used before it is declared, one that refers to itself
  through any chain of names (as `random` definitions may not), one that takes the name of a state,
  `random`, argument, bound name, built-in operation or another `let` in scope, and a name never used.
  Types are inferred as for every expression.
- **Names are expanded before the specification is checked**, so the checker, the run and its reports see
  the expression written out. A report shows the states a name's expression read, as for any expression,
  and a mistake inside a name, such as a type that does not fit or a missing map entry, points into the
  `let` line.
- **Layout.** A `let` line breaks as any expression does (ADR 0040). `pbt fmt` never inlines or extracts
  names.
- **Use.** `docs/language.md` gives the rule the open question asks for. Name a rule the specification
  relies on, and a path or a record that a reviewer would otherwise compare copy by copy, and say in a
  comment above a top-level name what it means for the service. Leave inline a value that is the same as
  another by coincidence, and anything used once.

### In the corpus

`shop.pbt`'s `cancel`, which has the two longest model lines in the corpus:

```text
action cancel(id from order_ids) {
  do http POST "/orders/{id}/cancel" to checkout.api
  let order = orders[id]
  let sku = order["sku"]
  let account = order["account"]
  when id not in orders               -> expect response with status 404, body {"error": "not_found"}
  when order["status"] == "cancelled" -> expect response with status 200, body order
  otherwise                           -> {
    expect response with status 200, body {...order, "status": "cancelled"}
    afterwards orders[id]["status"] becomes "cancelled"
    afterwards stock[sku]["available"] becomes stock[sku]["available"] + order["quantity"]
    afterwards balances[account] becomes balances[account] + order["amount"]
  }
}
```

`order` is read only in the rules after `id not in orders`, so it is never looked up when it does not
exist; with 2(a) it would be. Each `afterwards` line still starts with the state it changes.

`fulfilment.pbt`'s `placement`:

```text
action placement(m from one of placed_order) {
  do sqs deliver m from sqs.orders
  let id = placed_order[m]
  let order = orders[id]
  let lines = placed_lines[m]
  let shipments = placed_shipments[m]
  when id in orders and order["status"] == "reserved"                                  -> {
    expect response with deleted all(s in sqs.shipments for each s in order["shipments"])
    for each s in order["shipments"] {
      expect sqs send to sqs.shipments with body s, group id
    }
  }
  when id in orders                                                                    -> {
    expect response with deleted true
  }
  when all(l["sku"] in stock and l["quantity"] <= stock[l["sku"]] for each l in lines) -> {
    expect response with deleted all(s in sqs.shipments for each s in shipments)
    …
  }
  …
}
```

A condition on each element of a list, such as a line being available, cannot be named without a
parameter, so it stays inline.

`canvases.pbt`, with a top-level name that reads the state:

```text
// The pixels of every canvas; the service holds 4,194,304 in all.
let pixels = sum(width[n] * height[n] for each n in width)

action put(name from names, w from sides, h from sides) {
  do http PUT "/canvases/{name}" to canvases.api with body {"width": w, "height": h}
  when pixels + w * h > 4194304 -> {
  …
```

`rooms.pbt`, with the rule it relies on named in each action:

```text
action post(viewer from viewers, room from room_ids, body from texts) {
  do graphql """…""" to rooms.api with
    variables {"room": room, "text": body},
    headers {"Authorization": "Bearer {viewer}"}
  // A room the viewer does not own looks like one that does not exist.
  let visible = room in owner and owner[room] == viewer
  when not visible -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["post"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise        -> { … }
}
```

`post`'s two rules with the same answer become one, and so do those of `get_room`, `subscribe` and
`delete_room`. The rule is named, but in each action, and the header is still written in each.

### Not decided here

- **Functions**, and with them a condition or a request part shared across actions, such as
  `visible(viewer, room)` or `auth(viewer)`. The direction discussed is option 1(d), functions as values
  that `let` names, written as in option 7(c). Whether they are needed is to be judged from the corpus once
  it uses names without parameters: what is still copied across actions, and whether the copies cost a
  reviewer more than a function would.
- **Names in the `service` block**, such as an image digest that `shop.pbt` repeats for two services.
  Its values are literals, read before any test case; whether a top-level name without state can stand
  there, and whether it replaces a port's name, stays with the open question "Naming values" and
  [ADR 0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md)'s entry points.
- **A conditional expression**, parameterised `random` definitions, and the layout of long parameter
  lists and `list of` definitions (option 9).
- **`<dependency>.<name>` for a `let`** of a dependency imitated from its specification
  ([ADR 0031](0031-imitated-dependencies-in-the-dsl.md)). A dependency's specification may use `let` as any
  specification may, but its names are its own.

## Consequences

- A specification can name a path, a value or a condition, and a reviewer reads the short name. In the
  corpus, the lines over 100 characters in `shop.pbt` and `fulfilment.pbt`'s rules go, leaving those
  that are long in themselves (parameter lists, `random` definitions, `command`), and actions that repeat
  a rule for a second condition lose those rules.
- What differs by the action's arguments is still copied across actions: the ownership checks of
  `projects.pbt` and `rooms.pbt` (named once in each action, with the rule's comment in each), the
  `Authorization` header in 17 actions, and conditions on each element of a list. This is the measure
  for whether functions are needed.
- A reader meets a name where the expression was, and has to look it up. Top-level names are one jump
  away; local ones are a few lines up. Reports show a name with its value, and a language server can show
  its expression.
- Names are substitution, so they add no evaluation rules: no order of evaluation, no caching, nothing
  that can differ from the expression written out.
- Every `afterwards` line still starts with the state it changes. An update that reads its own target
  still writes it twice, short once its keys are names; if that proves too long, update forms (option
  3(b)) can be added later without changing what a name is.
- Patterns cannot be named, so what the service sends stays written where it is expected. The `errors`
  pattern for a missing room or project is still written out in each action that answers with it, about
  once per action once its rules are joined.
- The parser, the checker (scope, cycles, unused names), the evaluator and `pbt fmt` change, and
  `docs/language.md` gains a section on names. The corpus is rewritten where the `Use` rule says, in the
  same change, and its planted bugs are still caught with the same shrunk cases.
- Every comparison with `=` in the corpus and the docs becomes `==`, mechanically, in the same change:
  11 lines in the corpus. Declarations and settings do not change. `docs/language.md`'s opening rule,
  "`=` always means is equal to", becomes "`=` gives a value, `==` compares, and nothing is assigned
  after it is given". This reverses ADR 0012's decision 9, whose status line says so once this is
  accepted.
- This settles the open question "Naming values", apart from names in the `service` block.
  "Named conditions" is settled within an action and stays open across actions, with functions.
  "Values that depend on the state" stays open.
