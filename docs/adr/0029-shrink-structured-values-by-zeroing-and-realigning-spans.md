# 0029. Shrink structured values by zeroing and realigning spans

- **Status:** Accepted
- **Date:** 2026-10-30
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md),
  [0024](0024-lower-a-choice-by-binary-search-while-shrinking.md),
  [0028](0028-generate-structured-and-invalid-input.md)

## Context

ADR 0028 generates structured values: objects, lists, text of a given length, and values one change away
from valid ones. One `orders` request body draws a few hundred choices. With the shrinker as it was, every
`orders` bug was caught within a few test cases, but none shrank to its known minimal case within the
budget of 1000 test cases. Three things stopped it:

1. **It restarted after every improvement.** The candidates are tried in a fixed order (ADR 0008, 0024):
   delete spans, delete blocks of 1 to 8 choices at every position, lower each choice. After each
   improvement it went back to the first candidate. For a long sequence, deleting blocks alone is four
   candidates per choice, so a few improvements spent the budget before any value was lowered: a
   `unit_price` of 100000 stayed.
2. **A value became simple only one choice at a time.** Turning a 50-character name into the shortest one
   took a run per character.
3. **A simpler value shifted everything after it.** When lowering a choice changes how many choices its
   value draws, such as an order for delivery becoming one for pickup (which has no address), or a length
   drawn at its boundary becoming an ordinary one, the choices that followed are read by the wrong
   generators. The test case then usually passes, and the simpler value is never kept.

## Options considered

1. **A larger budget.** Hides the cost, which grows with the size of the values, and makes every shrink
   slower.
2. **Generators that draw fewer choices.** Helps a little, but structured values are large by nature.
3. **Three changes to the shrinker** (Hypothesis has similar ones):
   - (a) **Go on from the last improvement.** After an improvement, the candidates of the new sequence are
     tried from the position where it was found, wrapping around; shrinking ends when a whole round finds
     nothing. Every candidate still gets its turn, so a locally minimal sequence is still the result.
   - (b) **Zero each span**, largest first: every choice in it becomes 0, which makes a whole value its
     simplest in one run.
   - (c) **Realign after a change inside one span.** When a candidate changes choices only inside one span
     (a lowered choice, or a zeroed span) and that span then draws a different number of choices, try once
     more with the choices after the span as they were before. The simplified value keeps its new shape,
     and the rest of the test case keeps its meaning.

## Decision

Option 3, all three. Two changes to generators go with it, so that their spans delete and realign cleanly:
the choice that adds a list element is drawn inside the element's span, and `invalid` chooses where to
change a value by a path (here, or into the n-th field of the generator, or the n-th element), not by a
position in a list of every place, which shifts when an earlier element is deleted.

## Consequences

- Every `orders` bug shrinks to the size of its known minimal case, with 105 to 1000 shrink runs. Over the
  100 seeds of `tests/detection.rs`, the other entries need about half the shrink runs they did (kv
  `stale-overwrite` from 559 to 280 on average, accounts `self-transfer` from 300 to 142), and
  `exact-withdraw` reaches its minimal case on all 100 seeds instead of 97. Detection is unchanged.
- `ten-items` still uses the whole budget: ten objects of three values are a long sequence. A shrink
  budget relative to the length of the sequence is the next step, if a larger case needs it.
- `byte-length` shrinks to 50 characters with one character of two bytes, not to 13 characters of four:
  fewer characters would need characters further from ASCII, and shrinking only moves towards the first
  characters of the alphabet. Its known minimal case in `expected.json` says so.
- Realigning costs one extra run for each lowered or zeroed value whose length changes and which did not
  fail at once.
