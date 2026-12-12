# 0080. Install pbt with a nix flake

- **Status:** Accepted
- **Date:** 2026-12-12
- **Deciders:** project owner
- **Related:** [0005](0005-manage-development-dependencies-with-devbox.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0009](0009-pin-the-rust-toolchain-with-rustup-inside-devbox.md),
  [0014](0014-command-line-interface.md), [0073](0073-run-firecracker-unprivileged-in-namespaces-of-the-vm-driver.md);
  open question "Shipping the VM driver and the guest"

## Context

`pbt run` in VMs needs more than the `pbt` binary: the VM driver `pbt-vmm`, signed on macOS with the
virtualization entitlement; the guest kernel, initrd and writable disk; `crane` and `mkfs.erofs` to prepare
images; and on Linux, Firecracker. Until now they came from building the repository with devbox, and
`pbt` found them in the development locations or through `PBT_VMM` and `PBT_GUEST` (ADR 0014). Nobody could
install `pbt` on a machine that does not build the project.

Nix already builds every one of these pieces for devbox (ADR 0005), and builds them for both macOS and
Linux. The guest's kernel is a fixed download with a known hash, and its agent cross-compiles to Linux musl
with `rust-lld` and no Linux toolchain, so even on macOS the guest builds without a Linux builder.

## Options considered

1. **A nix flake that builds `pbt`, the driver and the guest, and wraps `pbt` to point at them.** One
   command installs everything at pinned versions, on macOS and Linux, and needs no change to how `pbt`
   finds its files. It requires nix.
2. **Bundle the driver and guest into the `pbt` binary**, unpacked on first use. One file to ship, but the
   driver must still be signed, the binary grows by about 20 MB, and `crane`, `mkfs.erofs` and Firecracker
   still have to come from somewhere.
3. **Download the driver and guest on first use** from release artifacts. Needs hosting, versioned
   releases and a signed download path, none of which exist yet.

## Decision

We will install `pbt` with a nix flake at the repository's root: `nix profile add github:…`, or
`nix run`. Its `pbt` package holds the `pbt` command, wrapped so that `PBT_VMM` and `PBT_GUEST` default to
the driver and guest it built, and with `crane`, `mkfs.erofs` and, on Linux, Firecracker on `PATH`.

- The flake pins its own nixpkgs, the revision devbox.lock resolves Firecracker from, and builds with the
  Rust toolchain `rust-toolchain.toml` pins (ADR 0009), through rust-overlay.
- On macOS the driver is signed with `rcodesign`, ad hoc, with the same entitlements file as
  `devbox run build-vmm`.
- The guest is laid out as `guest/build.sh` lays out `guest/out/`, with the same kernel, but without the
  virtualization probes and their files, which only `devbox run test-virt` uses.
- It supports Apple Silicon Macs and x86_64 and aarch64 Linux. Nixpkgs no longer builds for Intel Macs.
- Development stays on devbox (ADR 0005). The flake builds only what a user of `pbt` needs.

## Consequences

- `pbt` is installable without cloning the repository or installing devbox.
- `pbt` now makes its copy of the guest's writable disk writable: a copy keeps the original's mode, which
  is read-only in the nix store, and Virtualization.framework refuses a read-only disk.
- The kernel's version and hashes are written in both `guest/build.sh` and `flake.nix`, and must change
  together.
- The guest's disk is sparse when nix builds it locally. Served from a binary cache, nix would unpack it
  whole, 1 GiB, and `pbt` would copy all of it once for each service it sets up. Before publishing builds
  to a cache, the disk should be made at first use or shipped compressed.
- Users without nix still have no way to install `pbt`. Other installers, such as Homebrew or Linux
  distributions' package managers, may be added later beside the flake; each will need the same pieces, and
  a way to sign the driver on macOS.
