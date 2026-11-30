# 0028. Generate structured and invalid input

- **Status:** Accepted; the `expect` line outside every action is removed, by [0040](0040-make-the-dsl-s-syntax-consistent.md); the corpus harness's comparison by each measure, by [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md)
- **Date:** 2026-10-30
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0012](0012-syntax-of-the-dsl-version-1.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md),
  [0019](0019-check-invariants-after-every-action.md), [0023](0023-draw-one-of-in-the-order-values-entered-the-state.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

A `random` definition draws flat values: text, text matching a regular expression, integers and durations
in a range, values drawn earlier, and values from the model (ADRs 0012, 0015, 0020). Most real services
take structured input: JSON objects with nested objects, arrays, optional fields, fields from a fixed set
of values, and fields that are required only when another field has a certain value. Most of their bugs are
in how they handle that structure, and above all in how they handle input that is almost right.

`corpus/orders` has nine planted bugs, and each needs a request body with a particular structure:

| Bug | What reaches it |
|---|---|
| `empty-items` | an array one element shorter than allowed |
| `ten-items` | an array at its longest allowed length |
| `bool-quantity` | a boolean where an integer belongs |
| `null-note` | `null` for an optional field |
| `express-address` | a field left out that is required only for some values of another field |
| `nested-extra` | a field that is not allowed, in a nested object |
| `byte-length` | text outside ASCII close to its longest allowed length |
| `sorted-items` | elements in an order that is not sorted, read back |
| `duplicate-sku` | two elements of an array with the same value in one field |

Three things are missing, not one:

1. **Describing valid structured input**: objects, arrays, optional fields, fixed sets of values, fields
   that depend on each other, and lengths of text and arrays.
2. **Invalid input**: values that are almost valid, which is where validation bugs are. Writing them by
   hand, one action per way of being wrong, is what a specification author will not do.
3. **Using structured values in the model.** A drawn order is useless if the specification cannot store it,
   read a field of it, add up its items or compare it with what `GET` returns. The model has text,
   integers, durations, times, maps and sets, and no lists or objects.

ADR 0019 also left "no `5xx`" to this record: a rule over every response, which matters once inputs are
generated whose responses are not stated one by one.

## Options considered

1. **Where structure is described.**
   - (a) **JSON, as in a request body, with generators in place of values**:
     `random items = {"sku": skus, "quantity": integer between 1 and 99}`. A `random` definition is
     written the same way as the body it produces, as a `body` pattern already is (ADR 0015). A name in a
     value's position is another `random` definition, and any generator can be written in place.
   - (b) Combinators: `object(sku: skus, quantity: integer(1, 99))`. Function-call syntax that nothing else
     in the language uses, and a second notation for JSON.
   - (c) A schema language, such as JSON Schema, inside the specification. Large, verbose, and its
     validation keywords do not all describe something that can be drawn. Importing a schema an API
     already has is a separate open question; it can produce (a).
2. **A fixed set of values.**
   - (a) **Literals as alternatives of `or`**: `"pickup" or "standard" or "express"`. A literal draws
     itself. No new construct, and the first is the simplest, as for every `or`.
   - (b) `one of ["pickup", "standard"]`. Reads well, but `one of` already draws from the model's state
     (ADR 0015), and would then mean two things.
   - (c) An `enum` declaration. A new kind of declaration for what `or` already says.
3. **Optional fields.**
   - (a) **`absent` as an alternative**: `"note": absent or notes`. It reuses `or`, and the shrinker moves
     towards leaving the field out when it is written first. `absent` is allowed only as a field's value.
   - (b) A marker on the key, `"note"?: notes`, as TypeScript writes it. A symbol to learn, and the order of
     simplicity between present and absent is fixed rather than written.
   - (c) `optional notes`. A word for what `or absent` already says.
4. **Fields that depend on each other**, such as an address that is required for delivery and not allowed
   for pickup.
   - (a) **Alternatives of whole objects, sharing fields with `...<name>`**:
     `{...basics, "shipping": "pickup"} or {...basics, "shipping": "standard", "address": addresses}`.
     `...` already means "more fields here" in a pattern (ADR 0015); `...basics` says which. The structure
     is visible as alternatives, which is how API documentation describes it.
   - (b) A filter: draw every field, then keep the value only if a `where` condition holds. Short to write,
     but it draws and throws away, which slows generation and shrinking, and a reader has to solve the
     condition to see which shapes exist.
   - (c) A field's generator that reads a sibling field. Ordering rules between fields, and a
     dependency that the reader has to trace.
5. **Lengths of text and arrays.**
   - (a) **`with length between <a> and <b>`**, after `text` and after `list of <random>`, reusing
     `between` from `integer between`. Lengths count characters (code points), as people count them.
   - (b) A regular expression, `text matching /.{1,50}/`. Works for text, not for arrays, and cannot be
     combined with a pattern for the characters.
   - (c) `list of 1 to 10 items`. Reads well, but `to` would be a second word for a range.

   **Elements that must differ**, as a whole or in a field such as `sku`: (a) **`unique` directly after
   the element**, `list of items unique` or `list of items unique by "<field>"`, before `with length`. The
   word sits by what it describes, always on the same side, as `matching` follows `text`, and
   `with length …` ends a list as it ends text. (b) Before the element, `list of unique items`, which
   reads well but has nowhere to put `by "<field>"` on the same side. (c) After the length,
   `list of items with length between 1 and 10 unique`, far from the elements it is about. (d) Draw a map
   and turn it into a list, which the language cannot express without functions.
6. **Invalid input.**
   - (a) By hand: a `random` definition for each way of being wrong, and an action for each. Possible with
     options 1 to 5 alone, but a real request body has dozens of ways to be wrong, and the author will
     write a handful.
   - (b) **Derived from the valid definition: `invalid <random>`** draws a value that is one change away
     from a value of the definition, and not itself a value of it. The framework knows the definition's
     structure, so it knows the nearby invalid values: one past each bound, a field left out or added,
     `null`, a value of another type. Together with **membership, `<value> in <random>`**, a specification
     states what the service does with any of them in one rule.
   - (c) Arbitrary JSON (fuzzing). Finds crashes, but almost every value is invalid in the same, first
     way, and the specification can say nothing about the response except "no `5xx`".
7. **Weights.**
   - (a) **Not now.** Boundary values (ADR 0018, and below) and `invalid` give the distributions the corpus
     needs. Weights fight the shrinker, which moves towards the first alternative regardless, and swarm
     testing was measured and not adopted (ADR 0018). No planted bug needs them.
   - (b) `3 times "standard" or "express"`. Easy to add later, without changing anything above.
8. **A rule over every response.**
   - (a) **An `expect` line at the top level** of the file, outside any action, which every action's
     response must also meet: `expect status any code where code < 500`. It is an `expect` line exactly as
     in an action, with `any` and `where` (ADR 0015).
   - (b) A `property` declaration with a block. A new kind of declaration for one line.
   - (c) An entry in the `service` block. The `service` block says how the service is run (ADR 0013), not
     what it must do.
9. **Structured values in the model.**
   - (a) **Lists and objects as values, used with the forms that exist**: a field is read by indexing,
     `order["items"]`, as a map's entry is; `count(x)` counts a list's elements; `for each` ranges over a
     list's elements as it does over a set's (ADR 0019), and also builds a list, `[<expr> for each x in
     xs]`; `...<value>` copies an object's fields into an object, as in a `random` definition; and an
     `afterwards` line can name a field below a map's entry, `placed[id]["status"]`. `*` multiplies
     integers.
   - (b) Records with declared fields. Type declarations, which ADR 0011 and 0012 left out on purpose.

## Decision

1a, 2a, 3a, 4a, 5a with `unique` after the element (a), 6b, 7a, 8a, 9a.

### `orders` with this record

```text
// Orders as nested JSON documents.
service orders {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}

// Every order the service accepted, by id: the order as it was sent, with its id, status and total.
state placed = empty map

random skus = text matching /[A-Z]{3}-[0-9]{3}/
random items = {
  "sku": skus,
  "quantity": integer between 1 and 99,
  "unit_price": integer between 0 and 100000,
}
random addresses = {
  "line": text with length between 1 and 100,
  "country": "DK" or "DE" or "NO" or "SE",
}

// What every order has, whatever its shipping.
random basics = {
  "customer": {
    "name": text with length between 1 and 50,
    "email": text matching /[^@ \t\r\n]{1,49}@[^@ \t\r\n]{1,50}/,
  },
  "items": list of items unique by "sku" with length between 1 and 10,
  "note": absent or text with length between 0 and 200,
}

// An address is required for delivery, and not allowed for pickup.
random orders = {...basics, "shipping": "pickup"}
  or {...basics, "shipping": "standard" or "express", "address": addresses}

random ids = one of placed or integer between 1 and 1000

// No request fails with a server error.
expect status any code where code < 500

action create(order from orders or invalid orders) {
  request http POST "/orders" on api with body order
  when order not in orders -> expect status 400, body {"error": "invalid_request"}
  otherwise                -> {
    expect status 201, body {"id": any id, "status": "open", "total": any total}
      where id not in placed
        and total = (sum of item["quantity"] * item["unit_price"] for each item in order["items"])
    afterwards placed[id] becomes {...order, "id": id, "status": "open", "total": total}
  }
}

action get(id from ids) {
  request http GET "/orders/{id}" on api
  when id in placed -> expect status 200, body placed[id]
  otherwise         -> expect status 404, body {"error": "not_found"}
}

action cancel(id from ids) {
  request http POST "/orders/{id}/cancel" on api
  when id not in placed                     -> expect status 404, body {"error": "not_found"}
  when placed[id]["status"] = "cancelled"   -> expect status 409, body {"error": "already_cancelled"}
  otherwise                                 -> {
    expect status 200, body {"id": id, "status": "cancelled"}
    afterwards placed[id]["status"] becomes "cancelled"
  }
}

action list() {
  request http GET "/orders" on api
  expect status 200, body {
    "orders": [
      {"id": id, "status": placed[id]["status"], "total": placed[id]["total"]} for each id in placed
    ],
  }
}
```

### New elements

**Generators**, in `random` definitions and after `from`:

| Form | Draws |
|---|---|
| `"text"`, `12`, `true`, `null` | that value |
| `{"<field>": <generator>, …}` | an object with those fields, each drawn from its generator |
| `{...<random>, …}` | an object with the fields of an object definition, and the fields after it; a field written after replaces one of the same name |
| `absent` | as a field's value only: the field is left out |
| `list of <generator> with length between <a> and <b>` | a list of that many elements |
| `list of <generator> unique with length …` | a list in which no two elements are equal |
| `list of <generator> unique by "<field>" with length …` | a list in which no two elements have the same value in that field |
| `text with length between <a> and <b>` | text of that many characters, from the same characters as `text` |
| `invalid <random>` | a value one change away from a value of the definition, and not a value of it |

- A generator in a field's or an element's place may be any generator, including alternatives with `or`
  and another definition's name. Inside a JSON object or list, `or` binds more tightly than `,`.
- `text` alone keeps its meaning: text of 0 to 32 characters.
- **Boundary values** (ADR 0018) extend to lengths: one time in four, a length is drawn from the ends of
  its range and the values next to them. Characters outside ASCII are drawn as part of `text`'s alphabet,
  as today, so text at its longest allowed length is often longer than that in UTF-8 bytes.
- **Shrinking** moves towards the first alternative of `or`, the shortest list, and the simplest element of
  each, as for every generator (ADR 0008). Removing a list's element is one of the shrinker's moves.

**Invalid values.** `invalid <random>` takes a value of the definition and changes one thing in it,
at one place in its structure:

| At | Changed to |
|---|---|
| any value | `null`, or a value of another JSON type: a boolean, an integer, a number with a fraction, text, a list, an object |
| an integer between `a` and `b` | `a - 1`, `b + 1` |
| text with a length | one character shorter or longer than allowed |
| text matching a pattern | text that does not match, of a length the pattern allows |
| literal alternatives | text that is none of them, such as one with its case changed |
| an object | without one of its fields that is not `absent`; with a field it does not have; an optional field present with a value of another type |
| a list | one element shorter or longer than allowed; with an element repeated where `unique` forbids it |

A changed value that is still a value of the definition, such as a field left out that another alternative
does not need, is drawn again. The kind of change and its place are choices, so the shrinker moves towards
the simplest change in the simplest valid value. `invalid` is not allowed on a definition that uses
`earlier` or `one of`, whose values depend on the test case.

**Membership.** `<value> in <random>` holds when the value is one the definition can draw, and
`not in` when it is not. It reuses `in`, which tests a map's keys and a set's elements. The definition may
not use `earlier`, `one of` or `invalid`. Text matching is the whole text, numbers with a fraction are
never integers, and an object has only the fields the definition allows.

**Structured values in the model.** Lists and objects are values, as in JSON:

- **Indexing** reads a field, `order["items"]`, or a list's element, `items[0]`. A field or element that
  does not exist is a mistake in the specification, as a map's missing entry is.
- **`count(x)`** counts a list's elements; **`<cond> for each x in xs`** and **`sum of … for each x in
  xs`** range over a list's elements in order.
- **`[<expr> for each x in xs]`** is the list of the expression's values, one for each element, in order.
  Over a map or set, the order is the order the keys or elements entered it (ADR 0023).
- **`{...<value>, …}`** is an object with the fields of `value` and those written after it, which replace
  fields of the same name. In a `body` pattern, a bare `...` keeps its meaning, "and possibly other fields".
- **`afterwards x[k]["<field>"] becomes e`** sets a field below a map's entry; the frame rule leaves the
  rest of the entry as it was.
- **`*`** multiplies integers.
- Types are inferred from the definitions, as before: `order["items"]` is a list of objects with a `sku`
  text, a `quantity` integer and a `unit_price` integer. An argument drawn from `orders or invalid orders`
  has the type of `orders`; an `invalid` value only ever reaches the rules that state it is not in
  `orders`, and reading a field it lacks is a mistake in the specification.

**A rule over every response.** An `expect` line outside any action applies to the response of every
action whose protocol has its fields, in addition to the action's own. It is checked first, and a failure
is a `response` violation. It may use `any` and `where` and nothing from an action's arguments or the
model's state.

## Consequences

- `orders` can be specified, and each of its bugs is reached: `empty-items` and `duplicate-sku` by
  `invalid`, `ten-items` and `byte-length` by boundary lengths, `bool-quantity`, `null-note`,
  `express-address` and `nested-extra` by `invalid`, and `sorted-items` by any list of two items not in
  order, read back with `get`. `null-note` is also caught by the rule against `5xx` alone. Each is
  measured with `tests/detection.rs` before the record is accepted, as ADR 0018's change was.
- `accounts`' `deposit_nothing` can draw from `invalid amounts`, but `accounts` answers
  `invalid_request` for a value of the wrong type and `invalid_amount` for a value out of range, so it
  keeps its own definition: a specification that distinguishes kinds of invalid input writes them as
  definitions and tells them apart with `in`.
- The model's `Value` gains lists and objects, and the checker gains structural types for them. Generation
  gains objects, lists with lengths and uniqueness, text with lengths, literals, `absent`, `invalid` and
  membership. `invalid` also needs a value the model has no other use for, a number with a fraction, which
  only ever goes into a request.
- A random definition is now also a description of a set of values, which the framework tests membership
  in. That is close to a type, but it is never declared for its own sake; it stays the definition values
  are drawn from (ADR 0012's option 5).
- Invalid input below the level of JSON values is not generated: bodies that are not JSON, objects with a
  field twice, strings with lone surrogates. They need the protocol adapter to send bytes the model's
  values cannot represent ([ADR 0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md)).
- The corpus harness compares JSON arguments only by kind (ADR 0006). It must measure them: each string in
  a structure no longer, each list no longer and each integer no larger than in the minimal case, with the
  same shape of objects. This is decided with the `orders` acceptance test.
- `for each` over a map ranges in the order its keys entered it, not sorted. Today's `for each` and
  `sum of` do not depend on the order, so no existing specification changes.
- This settles the open question on the generation language, apart from weights and boundary values that
  a specification asks for, which stay open. Exhaustiveness checking gains an input:
  with `in`, a rule's condition can name a definition, which a checker can compare with the values the
  action's arguments are drawn from.
- The regular expression for emails needs negated classes, which the dialect does not have yet (the open
  question on matching text). Until then, `orders.pbt` uses a class of the characters it allows.
