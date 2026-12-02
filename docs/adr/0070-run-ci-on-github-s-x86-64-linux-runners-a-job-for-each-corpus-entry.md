# 0070. Run CI on GitHub's x86_64 Linux runners, a job for each corpus entry

- **Status:** Accepted
- **Date:** 2026-12-01
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0068](0068-develop-and-test-on-linux-in-a-lima-vm-on-macos.md),
  [0069](0069-run-firecracker-unprivileged-in-namespaces-of-the-vm-driver.md); open question "CI platform"

## Context

The repository is on GitHub, and every corpus entry should be checked on every push, with plain processes
and in microVMs. Running the VM tests needs `/dev/kvm`. GitHub's hosted macOS runners cannot run nested
VMs (ADR 0007), and its arm64 Linux runners do not expose `/dev/kvm`
([actions/runner-images#14062](https://github.com/actions/runner-images/issues/14062)). Its x86_64 Linux
runners do. Until now the guest was built for aarch64 only, although ADR 0007 asks for both architectures.

## Options considered

1. **GitHub's x86_64 Linux runners**, after building the guest for x86_64 as well. Free for a public
   repository. They are VMs themselves, so Firecracker runs nested, and their timings are not bare metal.
2. **Self-hosted or third-party runners** with KVM on arm64, or on bare metal. No port needed, and real
   timings, but they cost money and need looking after.
3. **No VM tests in CI**, only plain processes. Cheap, but the VM driver and the guest would be checked
   only by hand.

## Decision

We will run CI on GitHub Actions' `ubuntu-24.04` (x86_64) runners, and build the guest for the host's
architecture: aarch64 or x86_64.

- `guest/build.sh` picks the kernel, glibc, Rust target, zig target and Go architecture from `uname -m`.
  VM images are prepared for the host's platform, and Go functions are built for its architecture.
- The workflow `.github/workflows/corpus.yml` builds the guest once, then runs the virtualization layer's
  probe tests in one job and each corpus entry in a job of its own. An entry's job runs
  `devbox run test-entry <entry>` with plain processes, then `devbox run test-entry <entry> vm` with every
  test case in a microVM, one test at a time. The same commands run on a developer machine.
- A job opens `/dev/kvm` to the runner's user and allows unprivileged user namespaces (ADR 0069).

## Consequences

- Every push checks every entry both ways. A failing entry fails only its own job.
- The macOS driver is still checked only on developer machines.
- CI's VM timings are nested, so ADR 0007's limit on restore time is still to be measured on bare metal.
- x86_64 is tested only in CI. A failure there that does not show on aarch64 has to be debugged through
  CI runs.
- This settles the open question "CI platform".
