# 0042. Write a condition on a matched value beside its `any`

- **Status:** Accepted
- **Date:** 2026-11-05
- **Deciders:** project owner
- **Related:** [0012](0012-syntax-of-the-dsl-version-1.md), [0021](0021-effects-in-the-dsl.md),
  [0040](0040-make-the-dsl-s-syntax-consistent.md)

## Context

`where <condition>` ends an `expect` line and states a condition on the values the line bound with `any`
([ADR 0012](0012-syntax-of-the-dsl-version-1.md), [ADR 0021](0021-effects-in-the-dsl.md)). When the line
breaks, [ADR 0040](0040-make-the-dsl-s-syntax-consistent.md) puts `where` on a line of its own, at the
head's indentation:

```text
expect response with
  status 201,
  body {
    "id": any id,
    "amount": quantity * stock[sku]["price"],
    "status": "placed",
  }
where id not in orders
afterwards orders[id] becomes …
```

At the head's indentation, `where` reads as a new line of the rule, like `expect` and `afterwards`, not
as the end of the line above it. It also stands as far from `any id` as the line is long.

`where` was put after the line so that a JSON body reads as JSON. But a pattern is already not JSON:
`any id`, `...` and expressions such as `quantity * stock[sku]["price"]` stand in it.

All ten `where`s in the corpus constrain the one name a line binds, and that name is an `id` or a
`token` that must be new (`where id not in orders`), sometimes also positive.

## Options considered

1. **Keep the syntax and change the layout: indent `where` one level below the head**, as the fields
   are. It reads as part of the line. But it looks like a field with no comma before it, and it still
   stands far from the name.
2. **Keep the syntax and change the layout: put `where` after the last field**, as in `} where id not in
   orders`. It continues the line. But it attaches to whichever field comes last, such as `errors […]`
   after `data {…}` in `projects.pbt`, or `status` written after `body`. So it reads as part of that
   field.
3. **Write the condition after `any <name>`**, as in `"id": any id where id not in orders`, and nowhere
   else. The condition stands beside the value it constrains, and a reader sees "any id, such that…"
   where the id is. There is one place for `where`: wherever `any` matches a value (a response's
   fields, JSON patterns, an effect's path, body or contents, and `{any name}` in text). A condition on
   two names goes after either one's `any`.
4. **Allow both, after the line and after `any`.** That gives two ways to write the same thing, which
   ADR 0040 removed elsewhere.

## Decision

We will take option 3.

- **`any <name> where <condition>`** matches any value, names it and requires the condition. The
  condition ends where the value ends: at the `,`, `]` or `}` that follows it, or at the end of the
  line. `and` and `or` stay inside it.
- **The condition may use** every name its line binds, wherever in the line it is bound, as well as the
  names the response bound (on an effect line) and anything else an `expect` line may use. Conditions
  are checked once the whole line has matched, so the order of the names does not matter. A condition
  on several names can go after any of their `any`s.
- **Its meaning is unchanged.** A line's conditions together are what its `where` was: the line matches
  only if all of them hold, checked as before.
- **`where` after an `expect` line is no longer a form.** `pbt check` reports it, with a message that
  shows the condition moved after the `any` it constrains. A `for each` block's repeated lines bind
  nothing, and so still have no `where`.
- **Layout.** `any id where …` is part of the value and stays on the field's line. If it is too long,
  each condition it joins with `and` goes on a line of its own, one level below the field. The rule in
  ADR 0040 that moves `where` to a line of its own at the head's indentation is dropped.
- **In text**, `{any name where …}` is allowed, so the rule holds everywhere. A condition that only pins
  the value, such as `where n = "2"`, should be written as the value instead.

## Consequences

- The ten conditions in the corpus each move into their body. For example, `shop.pbt`'s body gets
  `"id": any id where id not in orders,` and loses its last line. Every rule with a body then ends at
  its closing brace or last field.
- The parser, `pbt fmt`, `pbt check`'s errors and their tests change. `docs/language.md` ("Values from
  the response", "Effects" and "Layout") is rewritten to match.
- A condition across several names has no single right place. Putting it after the `any` that reads
  best is left to the writer, and `pbt fmt` does not move it.
- `where` in text, inside `{…}` in a string, cannot contain a string, since none can stand inside `{…}`.
  A condition on text matched inside a string, such as a file's name, can still compare it with names
  and other values. No current specification needs a string there.
