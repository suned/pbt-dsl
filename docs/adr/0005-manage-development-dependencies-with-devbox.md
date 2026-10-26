# 0005. Manage development dependencies with devbox

- **Status:** Accepted
- **Date:** 2026-10-26
- **Deciders:** project owner
- **Related:** [0002](0002-implementation-language-rust.md), [0004](0004-verify-framework-with-planted-bug-corpus.md)

## Context

The project needs more than one toolchain. The framework is written in Rust, and the reference corpus
already contains a Python service, with other languages to come. Contributors, CI and agent sessions must
all get the same tool versions without installing anything globally.

## Options considered

1. **Each contributor installs tools by hand**, guided by a README. No setup cost, but versions drift
   between machines and CI.
2. **Language-specific version managers** (rustup toolchain files, pyenv, nvm). Each one pins its own
   language, but every new language brings another tool.
3. **nix through devbox.** One `devbox.json` and its lock file pin every tool, for every language, on macOS
   and Linux. It requires nix and devbox on the host.

## Decision

We will declare every development dependency in `devbox.json` and pin it in `devbox.lock`. Commands are run
through `devbox run` or inside `devbox shell`, and project scripts are devbox scripts. New tools are added
with `devbox add`, never installed globally.

## Consequences

- Each new language in the corpus costs one `devbox add`, not a new setup procedure.
- Contributors and CI need nix and devbox installed.
- The first run downloads packages from the nix cache, so it is slow and needs network access.
