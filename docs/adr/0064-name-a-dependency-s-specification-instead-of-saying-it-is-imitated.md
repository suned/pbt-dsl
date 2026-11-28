# 0064. Name a dependency's specification instead of saying it is imitated

- **Status:** Accepted
- **Date:** 2026-11-28
- **Deciders:** project owner
- **Related:** [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0059](0059-keep-one-model-per-service-and-choose-per-run-how-each-runs.md),
  [0061](0061-imitate-a-service-from-its-real-specification.md),
  [0063](0063-run-several-specifications-together.md); open question "How infrastructure is played, if the
  run chooses"

## Context

A dependency with a specification of its own is written `imitate "<file>"` (ADR 0031). Since ADR 0063, the
command line decides how it is played. `pbt run users.pbt` imitates `people.pbt`, but
`pbt run users.pbt people.pbt` runs it live and carries the requests to it. ADR 0063 kept the keyword: it
says how the dependency is played unless the run runs it.

The line now says something the run may overrule. Someone reading `users.pbt` cannot tell from it that the
dependency may be a live service whose answers are checked. ADR 0059 makes how a service runs the run's
choice, not the specification's, so the file should say only what the specification decides: which
specification describes the dependency, and the values of its settings.

The other first lines of a dependency block, `imitate sqs at "…"` and `run "<image>" at "…"`, still say
what plays the dependency, and no run overrules them. Whether a run may ever play `imitate sqs` from a
real queue is still an open question.

## Options considered

1. **Keep `imitate "<file>"`** (ADR 0063). No change. The line reads as a promise the run can break, and
   every reader of a specification run with others has to learn that exception.
2. **`specification "<file>"`**: the line names what describes the dependency. Imitated in a run of one,
   live when the run names the file too. It reads with the `setting` lines below it, which give values the
   named specification declares. It is a long keyword on a line written once per dependency.
3. **`spec "<file>"`**: the same, shorter. The language uses whole words elsewhere (`dependency`,
   `invariant`, `eventually`), and the docs already say "specification".
4. **A verb phrase, `described by "<file>"` or `follows "<file>"`.** Reads as English, but it is two words
   where every other first line is one keyword, and "follows" suggests the service obeys the file rather
   than that the file describes it.
5. **Say both in the file, such as `imitate or run "<file>"`.** Puts the run's choice back in the
   specification, against ADR 0059 and 0063.

## Decision

Option 2, proposed. **A dependency described by a specification starts with `specification "<file>"`.
How it is played is the run's choice: imitated unless the run runs that file live (ADR 0063).**

`deposits`' payment provider, today written with `imitate "provider.pbt"`, becomes:

```text
dependency provider {
  specification "provider.pbt"
  webhook_url = "http://{deposits.api}/webhooks/provider"
  secret = "whsec_test"
}
```

The file is relative to this specification, as before. The lines after it give the values of the
settings the named specification declares. A dependency whose specification declares no settings is just
the first line:

```text
dependency people {
  specification "people.pbt"
}
```

- Everything ADR 0031, 0061, 0062 and 0063 say about such a dependency is unchanged: its ports, `{…}`,
  settings, joined infrastructure, consumers and live runs.
- `imitate "<file>"` becomes a mistake whose message gives the new line. Nothing reads the old form, since
  the language has no released users.
- `imitate <imitation> at "…"` and `run "<image>" at "…"` are unchanged.

## Consequences

- A specification no longer says how a described dependency is played. Its report and the command line
  together say it, as ADR 0063 already prints.
- The corpus, the tests, `docs/language.md`, the README and the pluto-mono specifications change their
  `imitate "<file>"` lines. That is seven files in this repository.
- The wording in the docs changes with it: "a dependency imitated from its specification" becomes "a
  dependency described by a specification", and "imitated" is used only where a run imitates it.
- If a run may one day play infrastructure from a real queue, `imitate sqs` will raise the same question.
  This record does not decide it.
