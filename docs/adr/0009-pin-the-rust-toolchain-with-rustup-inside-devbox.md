# 0009. Pin the Rust toolchain with rustup inside devbox

- **Status:** Proposed
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0005](0005-manage-development-dependencies-with-devbox.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md)

## Context

ADR 0005 pins every development dependency in `devbox.lock`. The Rust toolchain came from nixpkgs that way.
The guest agent (ADR 0007) must be cross-compiled for `aarch64-unknown-linux-musl`, and the nixpkgs Rust
packages ship the standard library only for the host. zig can serve as a cross linker, but it cannot provide
Rust's standard library for another target.

## Options considered

1. **rustup, installed by devbox**, with a `rust-toolchain.toml` that pins the version, components and
   targets. This is the standard way to get extra targets. The toolchain is downloaded from the Rust
   project, not from nix.
2. **A nix Rust overlay** (oxalica's `rust-overlay` or fenix) through a flake. It keeps everything in nix,
   but needs a flake next to devbox and a more involved setup.
3. **Write the guest agent in Go**, which cross-compiles without extra setup. That departs from ADR 0002
   for one component.

## Decision

We will get Rust from `rustup`, installed through devbox, and pin the toolchain in `rust-toolchain.toml`:
the exact version, `clippy`, `rustfmt` and the `aarch64-unknown-linux-musl` target. devbox keeps rustup's
files inside the project (`.devbox/virtenv/rustup`). Static musl binaries are linked with `rust-lld`, so no
C cross toolchain is needed for Rust code.

This is the one exception to ADR 0005's rule that versions are pinned in `devbox.lock`. Every other tool
is still managed by devbox alone.

## Consequences

- The first `cargo` command in a fresh checkout downloads the pinned toolchain.
- Changing the Rust version means editing `rust-toolchain.toml`, not running `devbox add`.
- New targets, such as x86_64 musl for a Linux CI host, are added in `rust-toolchain.toml`.
