# 0015. Syntax of the DSL, version 2

- **Status:** Accepted; invariants replaced by [0019](0019-check-invariants-after-every-action.md)
  (conditions on the model, checked after every action); the order `one of` draws in replaced by
  [0023](0023-draw-one-of-in-the-order-values-entered-the-state.md) (the order values entered the state)
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0006](0006-layout-of-a-reference-corpus-entry.md), [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0011](0011-form-of-the-dsl-and-its-model-language.md), [0012](0012-syntax-of-the-dsl-version-1.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

Version 1 (ADR 0012) was scoped to `kv-store`: text keys, text bodies and a map of strings. The second corpus
entry, `accounts`, is a JSON API over HTTP with ids chosen by the service, balances, and transfers between
two accounts. Its planted bugs each need something version 1 lacks: integers and comparisons
(`zero-deposit`, `exact-withdraw`), a state that changes from its own earlier value (`exact-withdraw`,
`self-transfer`), a value taken from a response (`reused-id`), and the types of JSON values (`thousands`).

A coding agent was asked to specify `accounts` in version 1, from SPEC.md and the ADRs alone. Its
specification passes `pbt check`, but covers only the error cases. It reported, in order of cost:

1. An `afterwards` line applies whatever the response was. A withdrawal that is refused must not change the
   balance, and version 1 cannot say so.
2. A value the service returns, such as a new account's id, cannot be read, kept, or used by later actions.
3. There are no integers to speak of: no arithmetic, no `<`, and no way to generate one.
4. JSON bodies are exact strings, with escaped braces, compared character for character.

This record decides the syntax for all four, scoped, as version 1 was, to what the corpus entry needs:
`accounts` written out in full is the worked example. The general generation language (invalid inputs,
weights, structured data) and rules that hold for every response (such as "no 5xx") stay open.

## Options considered

1. **Postconditions that belong to one rule.**
   - (a) **The outcome after `->` may be a block**: `when … -> { expect …; afterwards … }`, and
     `when … -> expect …` stays as the one-line outcome of a rule without postconditions. Every rule keeps
     the form "condition `->` outcome". `afterwards` lines outside the rules still apply whatever rule
     matched, as in version 1. Unambiguous, and familiar from `when` in Kotlin and `match` in Rust, where
     an arm is an expression or a block.
   - (a′) A block without the arrow: `when … { … }`. One character shorter, but rules would then have two
     forms, with and without `->`.
   - (b) Continuation lines under a rule's `->`. Reads well, but braces do not delimit the rule, so an
     `afterwards` line after the last rule could belong to that rule or to the whole action. kv-store's
     `put` would silently change meaning.
   - (c) A condition on each postcondition (`afterwards when …: …`). Repeats every rule's condition.
2. **The state before and after the action, in one line.** Version 1 reads every name as the state before
   the action, so with `+` added, `afterwards counter = counter + 1` would be allowed. Read as equality,
   which ADR 0012 says `=` always is, it can never be true; read as it is meant, it is an assignment.
   - (a) Keep version 1's reading.
   - (b) **A word for the change: `afterwards counter becomes counter + 1`.** The word carries the change,
     so the right-hand side naturally means the value before, and the line still states an outcome rather
     than giving an instruction. Every expression in an action then means the state before; only what an
     `afterwards` line describes is the state after. `=` keeps a single meaning, equality, everywhere.
   - (c) Mark the state before: `afterwards counter = old counter + 1`, as contract languages do (Eiffel,
     JML, Dafny). Keeps `=`, but marks every reference rather than the change once, and a bare name then
     means the state before in `when` and `expect` lines and the state after in `afterwards` lines. `old` is
     known mostly to readers of contract languages.
   - (d) Mark the state after, as TLA+ does with `counter'`. Precise, but unfamiliar and easy to miss.
   - (e) Assignment, `counter := counter + 1`, or `counter += 1`. Familiar, but reverses ADR 0012's option 9:
     it is an instruction to the framework, next to statements such as `key not in store`, and makes the
     frame rule and the table of postconditions pointless.
   - (f) Other words and symbols. `is` (`counter is counter + 1`) is another word for equality and has the
     same contradiction as `=`. `<-` is the textbook assignment arrow, and `amount<-1` would be ambiguous
     next to `<` and negative literals. Reusing `->` would give the rule arrow a second meaning, often in
     the same block. `=>` looks almost like `->` and usually means implication. `|->`, mathematics' "maps
     to", is accurate but few developers know it. Every symbol has to be learned; a word explains itself.
   - (g) Relative forms, `balance increases by amount`. They read best for counters, but cover only `+` and
     `-`, and two of them on the same entry (a transfer to the same account) would need a rule for
     combining them, which could make a wrong specification right by accident. They can be added later as
     shorthand, if they are wanted.
3. **Values taken from a response.**
   - (a) A name in a pattern that is not yet defined binds the value found there. Short, but a reader
     cannot tell a binding from a comparison without knowing every name in scope, and adding a `state`
     with the same name later would silently turn the binding into a comparison.
   - (b) **An explicit binding, `any <name>`**, inside a pattern: `body {"id": any id}`. Conditions on
     the bound value follow the `expect` line with **`where`**.
   - (c) Field access on the response (`body.id`). The same path is then repeated wherever the value is
     used.

   Where the conditions on a binding go:
   - (a) **After the pattern**, with `where`. The pattern stays the shape of the response, written as JSON,
     which is what a reviewer reads first, and a condition that involves several bindings (one value after
     another, or two balances that add up) has a natural place.
   - (b) Next to each binding, inside the pattern: `{"id": any id where id > 0, "balance": 0}`. The
     condition sits next to the value it constrains, which helps when there are many bindings. But
     predicates are mixed into the shape, so the pattern no longer looks like JSON. A reader has to find
     where each condition ends among the commas that separate fields. A condition on several bindings
     still needs (a), so there would be two places for conditions.
   - (c) A shorthand for one condition on one binding, `any id not in issued`. It reads as English, but does
     not extend to two conditions (`any id > 0 and not in issued` has no subject after `and`), and would be
     a second way to write a condition.
4. **JSON bodies.**
   - **Syntax:** (a) **JSON as written**, with quoted keys, so a body can be pasted from an API's
     documentation, and every reader and agent already knows it. (b) Bare keys (`{id: any id}`). Shorter,
     but a second notation for the same thing.
   - **Matching objects:**
     - (a) Partial: an object pattern checks the fields it names and allows others, as Pact and JSON
       Schema do by default. A service may add a field without breaking its specifications. But a pattern
       that looks like a body is read as the body: `{"error": "not_found"}` would also accept
       `{"error": "not_found", "balance": 120}`. Leaked fields, such as a password hash, are not caught,
       and saying that a field is absent would need syntax of its own. The partial matching of `expect`
       is not a reason for it: `expect` chooses which parts of the response to check, from the fixed list
       the protocol defines, while an object is open-ended data.
     - (b) **Exact by default, with `...` for "and possibly other fields"**:
       `{"id": id, "balance": balances[id], ...}`. What a reviewer reads is what is checked, and where an
       object is open the pattern says so. `...` is how API documentation commonly writes "more fields". A
       service that adds a field fails the specification, and the report shows the new field, which is a
       change a reviewer should see.
     - (c) Partial by default, with a marker such as `exactly {…}`. The case a reviewer is most likely to
       misread, a pattern that looks complete but is not, would be the unmarked one.
5. **Numbers.** (a) **Integers only** for now, which is what counts, ids and amounts in minor units need.
   (b) Fractional numbers as well. Their comparison and rounding rules are a decision of their own, and no
   corpus entry needs them yet.

   The name says what the values are: **`integer`**, not `number`. Fractional numbers would otherwise
   either change what `number` means, or get a name that makes `number` look like the general one. The
   names left for them mean different things: `decimal` for exact decimals, which is what APIs usually
   mean by prices and rates, and `float` for binary floating point, whose comparisons need a tolerance.
   "Number" stays a word of the documentation, for what JSON calls a number, not a type.
6. **Generating integers and drawing from the model.**
   - Ranges: (a) **`integer between 1 and 1000`**, inclusive at both ends, as it reads. (b) `1..1000`,
     whose upper end is inclusive in some languages (Kotlin, Ruby) and exclusive in others (Rust).
   - Ids: they are chosen by the service, so they cannot be drawn at random or reused with `earlier`.
     (a) **`one of <state>`** draws from the model: something for which `… in <state>` is true, so an
     element of a set or a key of a map. It agrees with `in`, which already tests a map's keys (ADR 0012),
     and has the same shape as `earlier`. (b) A generator fed by bindings, such as "the ids `open`
     returned". It would duplicate what the model already keeps.

     Other names: `any of` (`any` binds a value in patterns, so one word would have two jobs), `a key of`
     and `an element of` (precise, but two forms where one does, and wordier), `member of` (reads as a test
     rather than a draw), `from` (already means "drawn from" in `id from ids`), and `existing` (reads oddly
     with most state names).
7. **Sets.** `accounts` must remember every id it has seen, closed or not. (a) **A set type**, with
   `afterwards id in issued` as its insert. (b) A map with placeholder values. Placeholders would appear in
   the specification without meaning anything.

## Decision

1a, 2b, 3b with conditions after the pattern (a), 4a with exact objects (b), 5a, 6a, 7a. Everything in
version 1 keeps its meaning, with one change of spelling: an `afterwards` line that gives a value is
written with `becomes` instead of `=`. kv-store's `put` changes from `afterwards store[key] = value` to
`afterwards store[key] becomes value`.

### `accounts` in version 2

```text
// Bank accounts over HTTP with JSON bodies.
service accounts {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}

// The open accounts and their balances, and every id the service has returned.
state balances = empty map
state issued = empty set

random ids = one of issued or integer between 1 and 1000
random amounts = earlier amounts or integer between 1 and 2000
random non_positive = integer between -1000 and 0

action open() {
  request http POST "/accounts" on api
  expect status 201, body {"id": any id, "balance": 0} where id > 0 and id not in issued
  afterwards balances[id] becomes 0
  afterwards id in issued
}

action get(id from ids) {
  request http GET "/accounts/{id}" on api
  when id in balances -> expect status 200, body {"id": id, "balance": balances[id]}
  otherwise           -> expect status 404, body {"error": "not_found"}
}

action deposit(id from ids, amount from amounts) {
  request http POST "/accounts/{id}/deposit" on api with body {"amount": amount}
  when id not in balances -> expect status 404, body {"error": "not_found"}
  otherwise               -> {
    expect status 200, body {"balance": balances[id] + amount}
    afterwards balances[id] becomes balances[id] + amount
  }
}

// Amounts are checked before the account, so the answer does not depend on it.
action deposit_nothing(id from ids, amount from non_positive) {
  request http POST "/accounts/{id}/deposit" on api with body {"amount": amount}
  expect status 400, body {"error": "invalid_amount"}
}

action withdraw(id from ids, amount from amounts) {
  request http POST "/accounts/{id}/withdraw" on api with body {"amount": amount}
  when id not in balances    -> expect status 404, body {"error": "not_found"}
  when amount > balances[id] -> expect status 409, body {"error": "insufficient_funds"}
  otherwise                  -> {
    expect status 200, body {"balance": balances[id] - amount}
    afterwards balances[id] becomes balances[id] - amount
  }
}

action transfer(source from ids, target from ids, amount from amounts) {
  request http POST "/transfers" on api with body {"from": source, "to": target, "amount": amount}
  when source not in balances    -> expect status 404, body {"error": "not_found"}
  when target not in balances    -> expect status 404, body {"error": "not_found"}
  when amount > balances[source] -> expect status 409, body {"error": "insufficient_funds"}
  // A transfer to the same account changes nothing.
  when source = target           -> {
    expect status 200, body {"from_balance": balances[source], "to_balance": balances[source]}
  }
  otherwise                      -> {
    expect status 200, body {
      "from_balance": balances[source] - amount,
      "to_balance": balances[target] + amount,
    }
    afterwards balances[source] becomes balances[source] - amount
    afterwards balances[target] becomes balances[target] + amount
  }
}

action close(id from ids) {
  request http DELETE "/accounts/{id}" on api
  when id not in balances -> expect status 404, body {"error": "not_found"}
  when balances[id] != 0  -> expect status 409, body {"error": "balance_not_zero"}
  otherwise               -> {
    expect status 204
    afterwards id not in balances
  }
}
```

### New elements

- **Rule blocks.** The outcome of a rule, after `->`, is either one `expect` line, as in version 1, or a
  block `{ … }` holding one `expect` line and any number of `afterwards` lines that apply only when that
  rule matched. `afterwards` lines outside the rules apply whatever rule matched. The formatter aligns
  the `->` of every rule in a run, with or without a block.
- **`becomes`.** Every expression in an action is evaluated in the state before the action: in `when`
  conditions, `expect` lines, `where` conditions, and on both sides of an `afterwards` line. What an
  `afterwards` line describes is the state after: `afterwards x becomes e` states that `x`, after the
  action, has the value `e` had before it. `=` is no longer used in `afterwards` lines, so it means
  equality everywhere; `afterwards x = e` is rejected with a suggestion to write `becomes`. The table of
  postconditions (ADR 0012) becomes:

  | Postcondition | What the frame rule leaves free | Update |
  |---|---|---|
  | `x becomes e` | all of `x` | replace `x` with the value of `e` |
  | `x[k] becomes e` | the entry `k` of `x` | insert or overwrite entry `k` |
  | `k not in x` | the entry `k` of the map or set `x` | delete entry `k`, if present |
  | `k in s`, for a set `s` | whether `k` is in `s` | insert `k` |

- **Integers.** New: negative literals (`-1000`), `+` and `-`, and the comparisons `<`, `<=`,
  `>` and `>=`. A result outside the 64-bit range is a mistake in the specification, reported with the
  test case that caused it. Integers and text are never converted into each other, except by interpolation
  (`"/accounts/{id}"`), which writes an integer in decimal. Error messages call the type "integer";
  version 1's messages say "number", and ADR 0012 calls `status` "a number" in the same sense.
- **Sets.** `empty set` is a set. `x in s` and `x not in s` test membership. As postconditions,
  `afterwards x in s` inserts and `afterwards x not in s` removes, as in the table above.

- **JSON values** are written as in JSON: objects with quoted keys, arrays, numbers, strings, `true`,
  `false` and `null`, and any expression in place of a value. In a request, `with body {…}` or
  `with body […]` sends the value as JSON, with the content type `application/json`. In an `expect` line,
  `body {…}` is a pattern: the body must parse as JSON and match it.
  - An object pattern matches an object with exactly the named fields, each with a matching value. With
    `...` as its last entry, as in `{"id": id, ...}`, the object may also have other fields. An array
    pattern matches an array of the same length, element by element; matching items in any order is left
    for later.
  - An integer matches only a JSON number with that value, and text only a JSON string, so `1000` does not
    match `"1,000"` or `"1000"`.
  - A string inside a JSON value is a string of the language, with `{…}` interpolation. The escape `\{` is
    still needed for a literal brace in a string; braces of the JSON value itself need none.
  - A pattern may span several lines. The formatter breaks it, one field per line, when the line would
    be too long.
- **Bindings.** `any <name>` in a pattern matches any value at that position and gives it the name. The
  value must have the type the name is used with elsewhere: `id` is used as an integer, so an id returned as
  `"1"` is a response violation. A binding is visible in the rest of its rule, including its `afterwards`
  lines. A name that is bound but never used, or bound twice, is an error.
- **`where <condition>`** at the end of an `expect` line adds a condition the response must meet, usually
  on its bindings: `where id > 0 and id not in issued`. It fails as a `response` violation, like the rest of
  the line. When the line would be too long, the formatter puts `where` on a line of its own, indented
  under `expect`, so the shape of the response stays on one line and its conditions on the next.
- **Generation:**
  - `integer between <a> and <b>`: an integer from `a` to `b`, both included. It shrinks towards the value
    closest to 0.
  - `one of <state>`: something for which `… in <state>` is true, from the model's state when the action
    is chosen: an element of a set or a key of a map. It draws in sorted order, so the smallest is the
    simplest and a shrunk case tends towards it; replay and shrinking need that order to be fixed. Like
    `earlier`, it cannot produce a value while the state is empty, and `or` then uses the other
    alternative. Drawing a map's values is left until something needs it.

### Actions whose arguments cannot be drawn yet

A `random` definition may consist only of alternatives that cannot always produce a value, such as
`random existing = one of balances`. An action with an argument drawn from it is **not chosen while the
argument cannot be drawn**: an action that closes an existing account becomes possible once an account
exists. This works like a precondition, and lets a specification aim actions at the success paths without
weights. Version 1 rejected a definition made only of `earlier` alternatives; that rule is relaxed to
match:

- a definition that can never produce a value, such as `random keys = earlier keys`, is still rejected
  when the specification is loaded;
- `random reused = earlier keys`, which can produce a value once `keys` has, is now allowed;
- if no action can be chosen at some step, the test case ends there. If none can be chosen in the initial
  state, the specification is wrong, and the run stops with exit code 2 (ADR 0014) rather than running
  empty test cases.

### Conflicting postconditions

Two postconditions can contradict each other in one test case and not in another. In `transfer`, the two
lines of `otherwise` give the same balance two different values when `source = target`. That is why the
specification needs its rule for a transfer to the same account. Without it, the framework reports a
mistake in the specification, with the shrunk test case that shows the contradiction, rather than a
violation by the service. Version 1 rejects contradictions that are visible when the specification is
loaded; this extends the same rule to those that depend on the values in a test case.

## Consequences

- `accounts` can be specified, and all five of its planted bugs can be caught. What SPEC.md says that the
  specification above still does not: the `invalid_request` errors (they need generation of invalid
  inputs), "no request returns a `5xx` status" (a rule over every response), and the invariant that
  balances add up to deposits minus withdrawals. The service has no endpoint that reports a total, so that
  invariant is a property of the model. Checking a model against itself is not a test of the service,
  though it can catch mistakes in the specification; see the open question on invariants over the model.
- This settles the open question "Before and after in one statement". The generation language stays
  open; `integer between`, `one of` and actions that wait for their arguments are its first additions.
- ADR 0012's status line records that this record extends it, and replaces `=` with `becomes` in
  `afterwards` lines. kv-store's specification changes by one line.
- The runtime does not change. Bindings come from the response, which the state machine's `check` already
  receives, and `one of` reads the model, which generation already sees. Generation now depends on values
  the service returned, so a test case replays exactly only if the service is deterministic, as its
  responses must be for any specification to hold.
- A mistake in the specification that shows only at run time (a contradiction or an overflow) is reported
  after shrinking, with exit code 2 (ADR 0014). Today such mistakes stop the run at once, unshrunk; the
  runtime needs a way to shrink them like violations.
- Comparing a shrunk case with a corpus entry's minimal case (ADR 0006) covers only strings. It needs
  integers (no larger in magnitude) and references to values the service returned (the same pattern of
  equality, as for strings). This is decided with the `accounts` acceptance test.
- `from` stays a keyword, so an argument cannot be named `from`. JSON keys are strings, so `"from"` in a
  body is unaffected.
- The language has no reference document; ADRs 0012 and 0015 describe it as decisions, not as a manual.
  A `docs/language.md`, kept current with each language ADR, is written with the implementation of this one.
