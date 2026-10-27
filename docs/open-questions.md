# Open questions

Undecided questions that need an ADR. When an ADR settles a question, delete the question here and link the
ADR from the commit. New questions go at the end of the relevant section.

Each entry says what is undecided, what depends on it, and any known options or constraints. The entries are
starting points, not recommendations.

## Virtualization layer

- **Isolation mechanism.** Containers (Linux namespaces and cgroups), microVMs (e.g. Firecracker), a
  user-space kernel (e.g. gVisor), syscall interception (seccomp, ptrace, eBPF), or a combination. Effect
  observation, clock control, state reset and host platform support all depend on this.
  [ADR 0007](adr/0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md) proposes a microVM per
  SUT, pending a spike.
- **Clock control.** How to give the SUT a controllable wall clock. Linux time namespaces offset only
  `CLOCK_MONOTONIC` and `CLOCK_BOOTTIME`, not `CLOCK_REALTIME`. Options include library interposition
  (libfaketime-style, which misses static binaries and direct syscalls), syscall interception, and a
  VM-level clock.
- **State reset between test cases.** Restart the process, snapshot and restore (filesystem, VM or process
  checkpoint with CRIU), or a reset hook the SUT provides. This affects cost per test case and so shrinking
  speed.
- **Host platforms.** Linux-only isolation with a VM on macOS, or native support on several platforms. ADR 0007
  proposes native support: Firecracker on Linux, Virtualization.framework on macOS.
- **Stateful dependencies.** How to run databases and similar services the SUT needs. Are they part of the
  SUT's sandbox, mocked, or both?
- **Resource measurement precision.** What "memory" means (RSS, peak, cgroup accounting), and how to keep
  measurement noise from causing flaky resource-bound failures.

## PBT runtime

- **Shrinking strategy.** Type-directed shrinking (QuickCheck/proptest style) or shrinking over the
  random choice sequence (Hypothesis style). The second composes better across generators and command
  sequences.
- **Build or depend.** Write the runtime or build on an existing crate.
- **Concurrency testing.** Whether to support parallel command execution with linearizability checking, and
  when.
- **Determinism and replay.** What a reproducible failure artifact contains (seed, choice sequence, recorded
  environment) and how to replay it when the SUT itself is nondeterministic.

## DSL

- **Form.** External language with its own parser, Rust embedded DSL (macros or builders), a data format
  (YAML, KDL or similar), or bindings from another language. This determines who can write specifications
  and how expressive the model language can be.
- **Model language.** How users write the reference model: a small expression language, Rust code, or
  something else.
- **Schema import.** Deriving generators and baseline properties from OpenAPI and GraphQL schemas.

## Protocol adapters

- **Adapter interface.** The boundary between the runtime and adapters, so new protocols (gRPC, WebSocket)
  can be added without changing the core.

## Verification of the framework

- **Languages and runtimes of the reference corpus.** Which languages the reference services and the
  virtualization probe program ([ADR 0004](adr/0004-verify-framework-with-planted-bug-corpus.md)) are
  written in, and when. Non-Rust targets (a static Go binary, glibc and musl binaries, Node, the JVM)
  exercise interception paths that Rust alone does not. Each one adds build and maintenance cost. The first
  entry is in Python ([ADR 0006](adr/0006-layout-of-a-reference-corpus-entry.md)). Which runtimes come next,
  and when, is still open.
- **CI platform.** Whether CI that exercises the virtualization layer runs on Linux only, and how
  contributors on macOS run the corpus locally. Depends on the host platform question above.

## Reporting

- **Failure output.** How minimized failures, observed effects and resource measurements are shown, and
  whether there are machine-readable formats for CI.
