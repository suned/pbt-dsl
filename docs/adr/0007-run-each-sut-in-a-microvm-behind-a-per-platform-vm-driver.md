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

## Spike results: Virtualization.framework (2026-10-27)

Run with `devbox run spike-vz` (since renamed `devbox run test-virt`) on an Apple Silicon Mac with macOS 26.6. The guest is a Kata Containers 4.3.1
arm64 kernel (6.18) with an initrd holding the agent and the probes, 2 vCPUs and 512 MiB. The SUT for the
timings is the Go probe's echo server. The Firecracker half has not been run yet.

| # | Criterion | Result |
|---|---|---|
| 1 | Boot and restore times | **Met.** From launch to the SUT answering through the agent's forwarder: cold boot median 160 ms (p95 179 ms, n=5), restore median 138–142 ms (p95 150–171 ms, n=20). Saving took about 110 ms and wrote 16.5 MiB. |
| 2 | Outbound connections and mocks | **Met.** Connections from the Go, musl and glibc probes to two mocked endpoints and one unmocked endpoint were logged exactly, in order. The mocks answered, and the unmocked connection was refused. |
| 3 | Clock control | **Met.** After the agent set `CLOCK_REALTIME` to 2001-01-01 and then jumped it by one day, all three probes read the target within 2 ms. |
| 4 | File effects | **Met.** A script that creates, modifies and deletes files, and also creates and then removes one, produced exactly one created, one modified and one deleted effect. |

The limit for criterion 1 is set from these numbers: a reset (restore until the SUT answers) must stay under
250 ms at the median on a developer machine. At that cost a shrink of a few hundred attempts takes about a
minute.

Findings that the design has to take into account:

- **A saved state restores only into an identical configuration.** Virtualization.framework gives each
  network device a new random MAC address by default, which makes restore fail with "invalid argument". The
  driver now sets a fixed MAC address. The machine identifier must also be the same, so the runner keeps
  it in a file.
- **Save refuses to overwrite a file**, so the runner removes an old state file first.
- **The guest clock does not move while a state is saved.** After a restore, the guest reads the time of
  the save, not the host's time. This suits test cases (every restore starts from the same instant), and
  the agent sets the clock whenever a test needs a particular time.
- **Every restore starts from the same guest state**, including the kernel's random number generator and
  TCP sequence numbers. This makes runs more reproducible. It also means that nothing inside the guest can
  tell two restores apart.
- **No Linux builder is needed on macOS.** The kernel is a pinned download, the glibc runtime is substituted
  from the nix binary cache, and the agent and probes are cross-compiled (rustup with `rust-lld`, zig, Go).
- **Restore is only a little faster than a cold boot** for this small guest, because the guest boots in
  about 160 ms. The gap will grow with SUTs that start slowly, such as an interpreter or the JVM, because
  restore skips the SUT's own startup.
- **The guest's close of a vsock connection is sometimes lost.** In about 1 in 1,000 connections made
  right after a restore, under parallel load, the host received the whole response but never the end of
  the stream. Tracing showed the guest agent had shut its side down. The HTTP adapter now ends a response
  at its `Content-Length` instead of waiting for the close, which removed the failures (0 in 6,000
  restores). A protocol whose messages end only when the connection closes would still hit this. The
  runtime's confirmation step reported the original failure as nondeterministic, not as a violation.
- **A VM costs more per test case than a plain process.** The kv-store corpus entry, at about 1,300 test
  cases per run, would spend about three minutes in resets, against about 20 seconds with plain processes.
  The plain-process runner stays useful for corpus entries that need no isolation.

## Spike results: Firecracker, nested (2026-12-01)

Run with `devbox run linux test-virt` (ADR 0068): Firecracker 1.18.0 in an Ubuntu 24.04 arm64 VM with
nested virtualization, on the same Mac as above, with the same guest image. The driver is described in
ADR 0069.

| # | Criterion | Result |
|---|---|---|
| 1 | Boot and restore times | **Not yet measured where it counts.** Nested: cold boot median 1.19 s, restore median 307 ms (p95 330 ms, n=20), save 635 ms writing 512 MiB. These include the cost of nested virtualization, so the limit must be checked on bare-metal Linux. |
| 2 | Outbound connections and mocks | **Met.** The same connections were logged in the same order, the mocks answered, and the unmocked connection was refused. |
| 3 | Clock control | **Met.** All three probes read the target within 205 ms of setting it, and within 14 ms of the jump. |
| 4 | File effects | **Met.** Exactly one created, one modified and one deleted effect. |

Findings:

- **Firecracker cannot pass a half-close from the host to the guest.** When the host side of a vsock
  connection closes its writing half, Firecracker shuts the guest's connection down in both directions,
  so a reply sent after that is lost. Virtualization.framework keeps the other direction open. The probe
  test now reads its echo without closing first. See the open question "Half-closed connections on
  Firecracker".
- **The guest clock moves across a restore**, by about half a second in the first restore. On macOS it
  does not. Tests that need a particular time set it through the agent either way.
- **A corpus entry runs about five times slower nested.** `kv_store_vm`'s `correct` took 188 s against
  34 s on macOS, and with five tests in parallel Python did not open its port within the 10 s ready
  timeout.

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
