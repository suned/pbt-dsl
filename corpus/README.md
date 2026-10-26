# Reference corpus

Small reference services with planted bugs. Together they are the framework's acceptance suite
([ADR 0004](../docs/adr/0004-verify-framework-with-planted-bug-corpus.md)). The layout of an entry is
defined in [ADR 0006](../docs/adr/0006-layout-of-a-reference-corpus-entry.md).

| Entry | Exercises | Language |
|---|---|---|
| [`kv-store`](kv-store/SPEC.md) | stateful model, commands, invariant | Python (stdlib) |

Check that every entry's variants behave as its `expected.json` says:

```sh
devbox run test-corpus
```

This checks the corpus, not the framework.
