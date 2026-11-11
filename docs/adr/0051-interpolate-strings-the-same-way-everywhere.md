# 0051. Interpolate strings the same way everywhere

- **Status:** Accepted
- **Date:** 2026-11-10
- **Deciders:** project owner
- **Related:** [0048](0048-imitate-api-gateway-in-front-of-lambda-functions.md),
  [open question: explicit interpolation](../open-questions.md#dsl)

## Context

A string `"…"` interpolates `{…}`; a literal brace is written `\{` or `\}`, and `"""…"""` is text without
escapes or interpolation. [ADR 0048](0048-imitate-api-gateway-in-front-of-lambda-functions.md)'s examples
write an API Gateway route's key as `key = "ANY /{proxy+}"`, which does not parse: `{proxy+}` is read as an
interpolation. Its first step of work made a string in a `dependency` or `platform` block literal text, so
that the example parsed as written. That rule was never recorded. It gave one string two meanings,
depending on the block it is written in.

## Options considered

1. **Keep the rule**: a setting's string is literal text. ADR 0048's examples parse as written, but a
   reader must know which block a string is in to know what `{` means, and the formatter must keep a
   setting's braces as written.
2. **Interpolate everywhere**, with `\{`, `\}` and `"""…"""` for literal braces, as before the rule.
3. **Interpolate only in an explicit format string**, such as `f"…"`, and never in `"…"`. The clearest of
   the three, but every specification that interpolates changes, and `"""…"""` needs another look.

## Decision

Option 2. A string means the same wherever it is written: `"…"` interpolates, and a literal brace is
written `\{` or `\}`, or the string is written `"""…"""`. A route's key is `"ANY /\{proxy+\}"`. ADR 0048's
examples are read with their braces escaped. Option 3 stays open, as a question of its own.

## Consequences

- The parser and formatter read and write a setting's string as any other; the rule's code is removed.
- Route keys in the language reference, the test fixtures and `corpus/notices` escape their braces.
- Whether interpolation becomes explicit, with a format string, is in `docs/open-questions.md`.
