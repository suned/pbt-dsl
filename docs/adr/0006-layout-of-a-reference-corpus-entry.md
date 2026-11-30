# 0006. Layout of a reference corpus entry

- **Status:** Accepted; amended by [0013](0013-run-configuration.md) (where the start command lives), [0041](0041-run-several-services-together.md) (an entry of several services, each in a directory of its own and accepting every variant) and [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md) (comparing a shrunk case with the minimal case in one order)
- **Date:** 2026-10-26
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0005](0005-manage-development-dependencies-with-devbox.md),
  [open questions: verification](../open-questions.md#verification-of-the-framework)

## Context

ADR 0004 asks for reference services with a correct version, planted-bug variants and expected outcomes. A
first entry is needed now, before the framework exists, so that the first vertical slice of the framework has
a target with known answers. Several choices recur for every entry, and the framework will depend on them:
how a variant is selected, how the framework starts the service and finds its port, and where expected
outcomes are stored.

## Options considered

1. **Variant selection.** (a) One binary with a runtime `--variant` flag. (b) A separate build per variant,
   so the correct build contains no bug code. Option (a) is simpler and gives every variant the same start
   command. Option (b) adds a build step per variant and gains little, because the framework sees only the
   service's network behaviour.
2. **Expected outcomes.** (a) A language-neutral JSON file next to the service. (b) Code in the framework's
   test suite. Option (a) lets both the framework (Rust) and the entry's own checks (in the entry's language)
   read the same data.
3. **Language of the first entry.** Rust (same toolchain as the framework) or a different language. Python
   with only its standard library was chosen. It is quick to write, needs no packages, and shows from the
   start that the framework is independent of the service's language.

## Decision

Each corpus entry is a directory `corpus/<service>/` containing:

- `SPEC.md`: the service's behaviour in prose. It is the oracle until the DSL exists.
- the service source. It accepts `--port <n>` and `--variant <name>`, binds to 127.0.0.1, and with port 0
  picks a free port and prints `listening on <port>` as its first line on stdout. An unknown variant makes it
  exit with a non-zero status. Each planted bug is a single branch on the variant name.
- `expected.json`: the start command as an argv template with `{port}` and `{variant}` placeholders,
  relative to the entry directory, and for each variant: a description, the violation kind (`null` for the
  correct version, otherwise one of ADR 0004's kinds), the known minimal failing case as a list of abstract
  operations, and the failing step with its expected and observed responses.
- `test_*.py` (or the equivalent in the entry's language): checks that the entry itself is right. The
  correct variant agrees with the spec on every minimal case, and each bug variant fails exactly as
  `expected.json` says. These checks do not test the framework.

**Comparing a shrunk case with the minimal case.** The concrete strings in a minimal case are examples. What
counts as the smallest string depends on the order in which a generator ranks characters, and that order
is the framework's choice, not the corpus's. The framework's shrunk case is therefore compared by shape:

- the same number of steps, with the same operation in each step;
- the same pattern of equality between arguments (for example, two steps that use the same key, or two
  values that differ);
- each string argument no longer than the one in the minimal case.

State is reset by restarting the process. Entries provide no reset hook, so the state-reset question stays
open.

The first entry, `kv-store`, is written in Python with only the standard library. The language of later
entries is chosen per entry, for what it exercises.

## Consequences

- The framework can run any entry without per-entry code: read `expected.json`, start the argv, read the
  port, and compare its report with the expected kind and minimal case.
- Operation names in `expected.json` are specific to each service. They are not a shared operation format
  and not DSL syntax.
- A minimal case is "known minimal" only by argument (the fewest steps and shortest strings that still
  fail). The entry's checks confirm that it fails and ends at the failing step, not that no smaller case
  exists.
- Shape comparison does not reward a shrinker for reaching a particular string, such as `"a"` rather than
  `"0"`. If exact strings ever matter, a later ADR can fix the character order.
- Entries in languages other than Python and Rust remain open, as do runtime-specific interception concerns.
