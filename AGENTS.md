# Working agreement for agents

This file is the entry point for coding agents working in this repository. Read it at the start of every
session.

## Read first

1. [`README.md`](README.md): what the project is, its components and its vocabulary.
2. [`docs/adr/README.md`](docs/adr/README.md): the index of decisions. Read every ADR whose status is
   `Accepted` and that touches the area you are working on.
3. [`docs/open-questions.md`](docs/open-questions.md): what is still undecided. Do not quietly settle an
   open question in code.
4. [`docs/language.md`](docs/language.md), before writing or changing a `.pbt` specification. Keep it
   current when a language ADR is implemented.

## Tools and dependencies

- Every development dependency is declared in `devbox.json` and pinned in `devbox.lock`
  ([ADR 0005](docs/adr/0005-manage-development-dependencies-with-devbox.md)). Never install tools globally
  or with a language-specific version manager. The one exception is Rust: devbox installs `rustup`, and
  `rust-toolchain.toml` pins the toolchain and its targets
  ([ADR 0009](docs/adr/0009-pin-the-rust-toolchain-with-rustup-inside-devbox.md)).
- Add a tool with `devbox add <package>` and commit both files.
- Run commands with `devbox run -- <command>`, or a project script with `devbox run <script>`. Put recurring
  commands in `devbox.json` as scripts and list them in the README.
- `devbox run` always runs from the repository root, whatever the current directory. Code under `guest/`
  is built for the guest (`aarch64-unknown-linux-musl`) and must be built from inside `guest/`, so that
  its `.cargo/config.toml` applies.
- The VM driver `pbt-vmm` only runs when signed with the virtualization entitlement. Build it with
  `devbox run build-vmm`, which signs it with macOS's own `codesign`.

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
