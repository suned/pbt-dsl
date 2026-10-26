# Working agreement for agents

This file is the entry point for coding agents working in this repository. Read it at the start of every
session.

## Read first

1. [`README.md`](README.md): what the project is, its components and its vocabulary.
2. [`docs/adr/README.md`](docs/adr/README.md): the index of decisions. Read every ADR whose status is
   `Accepted` and that touches the area you are working on.
3. [`docs/open-questions.md`](docs/open-questions.md): what is still undecided. Do not quietly settle an
   open question in code.

## Decisions are recorded, not implied

- **Follow accepted ADRs.** If a task conflicts with one, stop and say so rather than working around it.
- **Record new decisions.** Write an ADR when you make a choice that a future contributor would otherwise
  have to reverse-engineer from the code or would be likely to undo by accident. Examples: choosing a
  dependency that shapes the architecture, defining a boundary between components, choosing a data format,
  settling an item in `docs/open-questions.md`, or rejecting an approach that looks obvious.
- **Do not record trivia.** Naming, local refactors and anything obvious from reading one file do not need
  an ADR.
- **Ask before deciding things that belong to the user.** Product scope, public DSL syntax and other
  user-facing commitments get an ADR with status `Proposed`. Ask the user to accept it; do not mark it
  `Accepted` yourself.
- **Never rewrite history.** Accepted ADRs are immutable apart from their status line. To change a decision,
  write a new ADR that supersedes the old one and update both status lines.
- **Keep the indexes current.** When you add an ADR, add it to the table in `docs/adr/README.md`. When an ADR
  settles an open question, remove the question from `docs/open-questions.md` and link the ADR in the commit.

Create a new ADR with:

```sh
scripts/new-adr.sh "Short imperative title"
```

## Keep the docs true

- When code changes something the README describes, such as components, layout or commands, update the
  README in the same change.
- When you discover a new unresolved question, add it to `docs/open-questions.md` instead of guessing.
- Do not add example DSL syntax, API shapes or code sketches to the docs before an accepted ADR settles them.
  Examples anchor later sessions on choices nobody made. Describe what something must be able to *express*,
  not how it is written.
