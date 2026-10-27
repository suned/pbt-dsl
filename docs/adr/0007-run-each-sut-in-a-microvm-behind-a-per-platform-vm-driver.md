# 0007. Run each SUT in a microVM behind a per-platform VM driver

- **Status:** Proposed
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0005](0005-manage-development-dependencies-with-devbox.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer)

## Context

The virtualization layer must isolate the SUT, observe its file and network effects, measure its resources,
control its clock, serve mocked external services and reset it between test cases (ADR 0003). The main
developer platform is macOS. CI is expected to run on Linux.

Clock control rules out most mechanisms that work inside a shared Linux kernel. Time namespaces cannot
offset `CLOCK_REALTIME`. Most clock reads go through the vDSO and never enter the kernel, so seccomp,
ptrace and eBPF interception do not see them. Library interposition misses static binaries and Go. A VM
whose guest kernel we control does not have these problems.

Every Linux isolation mechanism also needs a Linux host, so macOS needs a VM in any case.

## Options considered

1. **Mechanisms inside a shared Linux kernel** (containers, seccomp, ptrace, eBPF), run in a Linux VM on
   macOS. Fast to start, but cannot control `CLOCK_REALTIME` for all runtimes, and gives two layers of
   indirection on macOS.
2. **A user-space kernel (gVisor)**, run in a Linux VM on macOS. Intercepts everything, including time,
   but a controllable clock would likely need changes to gVisor. Linux only, with the same indirection on
   macOS.
3. **A microVM per SUT on Linux only** (Firecracker on KVM), run in a Linux VM on macOS. Full control of the
   guest, but on macOS it needs nested virtualization, which is limited to recent hardware and OS versions.
4. **A microVM per SUT on both platforms, behind a per-platform VM driver.** Firecracker on Linux,
   Virtualization.framework on macOS, with everything else shared. Native on both platforms. The cost is
   two drivers to maintain and an agent running inside the guest.

## Decision

We will run each SUT in its own microVM. The virtualization layer is split into two layers.

**SUT runner.** The boundary the PBT runtime uses. It starts the SUT, gives its address, resets it, stops it,
controls its environment and collects observations. The runtime does not know how the SUT is hosted. A plain
process runner without isolation implements the same boundary, for corpus entries and development work
that need no virtualization.

**VM driver.** The only platform-specific part. It boots a Linux kernel and initrd with a given CPU count and
memory size, attaches block devices, attaches a network device as a stream of Ethernet frames, opens a
vsock channel to the guest, saves and restores the full machine state, and stops the VM. There are two
drivers:

- **Firecracker** on Linux (KVM, x86_64 and aarch64);
- **Virtualization.framework** on macOS (Apple Silicon, arm64 guests).

A driver promises only what both drivers can provide. Features that only one backend has, such as
Firecracker's incremental snapshots or Virtualization.framework's virtio-fs, are not used through the
driver boundary.

Everything above the driver is shared:

- **Guest agent.** A Rust program inside the guest, reached over vsock. It starts the SUT, sets and jumps the
  guest clock, observes file effects (with fanotify or by diffing an overlay's upper directory), measures
  resources from the guest's cgroups, and forwards the framework's requests to the SUT's port.
- **Host-side network handling.** It reads the guest's Ethernet frames, records outbound connections and
  answers them from mocks. The framework's own requests to the SUT go over vsock through the agent, so the
  frame stream carries only the SUT's outbound traffic.
- **Guest image.** One kernel and initrd recipe, built with nix for both architectures. Corpus services are
  built for both architectures as well.

Reset is done by restoring a saved state taken after the SUT has started, or by rebooting the VM if restore
turns out to be slower.

## Acceptance criteria

This ADR stays `Proposed` until a spike shows, with the probe program from ADR 0004 on both drivers:

1. booting a VM to a ready SUT, and restoring a saved state, are fast enough for shrinking to stay practical;
2. the Ethernet frame capture records every outbound connection the probe opens, and a mock can answer it;
3. the agent can set and jump `CLOCK_REALTIME` and the probe sees the change, when the probe is a glibc
   binary, a static musl binary and a Go binary;
4. file effects written by the probe are all observed, with nothing extra reported.

The spike sets concrete limits for (1) once there are measurements to base them on.

## Consequences

- If accepted, this settles the isolation mechanism and host platform questions. It also answers most of
  the clock control question (through the guest kernel and the agent) and part of the state reset question
  (snapshot restore or reboot). Stateful dependencies and resource measurement precision stay open.
- Clock control works the same for every runtime, because the guest kernel owns the clock. Freezing time or
  moving `CLOCK_MONOTONIC` backwards is still not possible.
- Outbound network traffic is observed outside the guest, so the SUT cannot hide or bypass it.
- The framework includes a guest agent, a guest image build and two VM drivers. Each driver must be kept
  working on its platform.
- Everything that runs in the guest must build for x86_64 and aarch64. Building Linux images on macOS needs a
  Linux builder, such as nix's `linux-builder`.
- Firecracker on Linux needs `/dev/kvm` and the right to create tap devices. Linux CI runners must provide both.
- The Virtualization.framework driver must be signed with the `com.apple.security.virtualization`
  entitlement. Restoring saved state needs macOS 14 or later.
- Hosted macOS CI runners probably cannot run nested VMs. Until a self-hosted Mac runner exists, the
  Virtualization.framework driver is tested only on developer machines.
- Resource measurements are taken inside the guest. Guest kernel overhead is excluded from the SUT's
  numbers, but it still affects wall-clock time.
