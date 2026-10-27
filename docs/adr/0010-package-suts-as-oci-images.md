# 0010. Package SUTs as OCI images

- **Status:** Accepted; amended by [0013](0013-run-configuration.md) (where the image is named, and that it may be a tag)
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0006](0006-layout-of-a-reference-corpus-entry.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md)

## Context

ADR 0007 runs every SUT in its own microVM. The guest image holds only the agent, so a SUT and everything
it needs at run time (an interpreter, shared libraries, data files) must reach the VM some other way. This
is a user-facing choice: it decides what users hand the framework to describe their application.

## Options considered

1. **OCI container images.** The user names an image, from a registry or built locally. Most services
   already have one. Images exist for every language and for both architectures, and Kata Containers and
   Apple's `container` run images in VMs in the same way.
2. **A root filesystem directory or tarball, plus a start command.** It is simple, but users must assemble
   the filesystem themselves, and there is no standard format for the metadata.
3. **A nix closure.** It is exact and reproducible, but only nix users can provide one, and anything
   missing from the binary cache needs a Linux builder on macOS.

## Decision

SUTs are packaged as **OCI images**.

- **What the user provides:** an image reference pinned by digest, optional local directories that are
  added as extra layers, and a start command. The image's config (`Env`, `WorkingDir`, `Entrypoint`, `Cmd`)
  supplies defaults.
- **Preparation:** the framework flattens the image for the guest's platform and writes it as a read-only
  EROFS disk image, which keeps file ownership without root. Each extra directory becomes another EROFS
  layer. Prepared layers are cached by content.
- **In the guest:** the layers are attached as read-only virtio-blk disks. The agent stacks them as
  overlayfs lower layers, on top of a tmpfs upper layer, and runs the SUT `chroot`ed into the merged root.
  File effects are the upper layer's contents, across the whole of the SUT's filesystem.
- **Snapshots:** a VM is saved after its SUT is ready. A saved state holds only RAM and device state, and
  the disks are read-only, so the state stays valid as long as the layer files do not change.
- **Corpus entries** (this extends ADR 0006): `expected.json` may name an `image`. The entry's own files
  are added as a layer at `/sut`, which is the working directory for the `start` command. The plain-process
  runner ignores `image`.

## Consequences

- Preparing a SUT needs registry access the first time. After that the layers come from the cache.
- An image is flattened into one layer for now. Images that share a base do not share disk space.
- The image's platform must match the guest's architecture: linux/arm64 on Apple Silicon, linux/amd64 on
  most Linux CI hosts. Pinning the multi-platform index digest lets the same reference work on both.
- The preparation tools (`crane`, `mkfs.erofs`) are development dependencies today. Shipping the framework
  to users will require bundling them or replacing them with library code.
- Building images is left to the user's own tooling. The framework only consumes images.

## First results (2026-10-27)

`corpus/kv-store` runs in `python:3.12-alpine` (arm64, 28 MB as EROFS) with its files as a second layer. Each
variant is booted and started once and then saved (26 MiB, about 0.5 s). Every test case restores that
saved state. With three VMs at a time on an Apple Silicon Mac, a test case costs 155–180 ms. All five
variants pass `devbox run test-vm`, with exactly the same detection counts, shrink attempts and shrunk cases
as with plain processes, because every restore starts from an identical state.

Findings:

- **Preparing the image needs no Docker and no root.** `crane export` and `mkfs.erofs --tar` keep the
  image's file ownership. `mkfs.erofs` rejects tar headers with empty numeric fields, so the entry layer's
  headers set uid, gid and mtime explicitly.
- **File effects include the runtime's own writes.** Python writes about 70 bytecode cache files when it
  starts, because the image ships without them. They happen before the snapshot, so they are part of
  every test case's starting state. Effect expectations will need a baseline taken at snapshot time.
- **A VM costs about 8 times as much per test case as a plain process** (about 170 ms against about 20 ms
  for kv-store). The definition of done held with the smaller budgets used for VMs.
