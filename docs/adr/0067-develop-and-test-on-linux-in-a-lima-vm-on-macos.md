# 0067. Develop and test on Linux in a Lima VM on macOS

- **Status:** Accepted
- **Date:** 2026-12-01
- **Deciders:** project owner
- **Related:** [0005](0005-manage-development-dependencies-with-devbox.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0068](0068-run-firecracker-unprivileged-in-namespaces-of-the-vm-driver.md); open question "CI platform"

## Context

ADR 0007 needs a Firecracker driver on Linux. Development happens on an Apple Silicon Mac. Firecracker
needs KVM, so its driver can only be built and tested on Linux.

Since macOS 15, Virtualization.framework can give a Linux VM nested virtualization on M3 and later chips.
A trial on an M5 Pro with macOS 26 found that an Ubuntu 24.04 arm64 VM gets a working `/dev/kvm` with a
GICv3. Firecracker booted the guest image unchanged, the agent answered over vsock, and a snapshot
restored. Restoring until the agent answered took 158 ms at the median. A cold boot took about 1.7 s, ten
times the 160 ms on macOS, spread evenly over the guest kernel's start: nested virtualization costs that.

## Options considered

1. **A Linux VM on the Mac, with nested virtualization.** No second machine, and the same repository and
   editor. Timings are not those of bare metal, and it covers only aarch64.
2. **A remote Linux machine**, rented or owned. Real timings, and x86_64 if wanted, but every change has to
   reach it, and it costs money while it exists.
3. **Linux CI only.** Nothing to set up locally, but a round trip through CI for every attempt.

## Decision

We will develop and test the Linux side in a Lima VM on the Mac, with nested virtualization.

- `scripts/linux-vm.yaml` describes the VM. Lima is pinned in `devbox.json` for macOS only, and Firecracker
  for Linux only.
- `devbox run linux <args>` (`scripts/linux.sh`) creates or starts the VM, copies the working tree into
  it, without what `.gitignore` excludes, and runs `devbox run <args>` there. For example
  `devbox run linux test-virt`.
- The VM works on its own copy. Builds for Linux therefore never overwrite macOS build output in
  `target/`, `.devbox/` or the corpus's `bin/` directories, and a build reads from a local disk, not a
  shared folder.
- Inside the VM, devbox installs the same tools as on macOS (ADR 0005). Its provisioning installs only
  nix, devbox and rsync, and sets the two host settings the Firecracker driver needs (ADR 0068).

Timings measured in this VM do not count towards ADR 0007's criterion 1. Those come from bare-metal Linux,
such as a CI runner with KVM.

## Consequences

- Any Mac with an M3 or later chip and macOS 15 or later can work on the Linux side without other
  hardware. Older Macs need a remote Linux machine, and the script does not support one yet.
- Only aarch64 is tested locally. x86_64 needs CI or a remote machine.
- Each `devbox run linux` copies the changed files first, which takes a moment. Changes made inside the VM
  are lost at the next copy, so edits are made on the Mac.
- The VM costs 8 GiB of memory while it runs. `limactl stop pbt-linux` (through devbox) frees it.
- This settles how contributors on macOS run the Linux side locally, which is part of the open question
  "CI platform". Whether CI runs on Linux only stays open.
