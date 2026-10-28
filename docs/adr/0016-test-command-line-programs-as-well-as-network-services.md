# 0016. Test command-line programs as well as network services

- **Status:** Proposed
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0013](0013-run-configuration.md), [0014](0014-command-line-interface.md),
  [open questions: protocol adapters](../open-questions.md#protocol-adapters)

## Context

ADR 0003 decided that the framework reaches the SUT **only through a network protocol**, HTTP and GraphQL
first. Command-line programs are a large class of software that this rules out: compilers, formatters,
linters, migration tools, package managers, and the CLIs that agents write alongside services. They have
the same need the project exists for: an agent writes them, and a human wants to review what they are meant
to do rather than how.

The most immediate one is `pbt` itself (ADR 0014). Its commands are a natural first target. `pbt fmt` should
be idempotent and should not change what `pbt check` says. `pbt check` should exit with `0` or `2` and never
crash. `pbt run` must keep the meaning of its exit codes. Today these are tested only by Rust unit tests.

Most of what the project has built already fits a command-line program:

- **The virtualization layer.** A CLI's main effects are often files it writes, which the guest agent
  already observes (ADR 0007). Its clock, its outbound network traffic and its resources are controlled and
  measured the same way as a service's. The agent can already run a program to completion (`Run`) besides
  starting a service (`Spawn`).
- **Stateful testing.** A CLI keeps its state in files, or in a service it calls, between invocations. A
  sequence of invocations against one filesystem, checked against a model, is a stateful test as ADR 0008
  defines it. Reset is the same snapshot restore.
- **The DSL's structure** (ADR 0011): an action makes one request and checks the outcome against the
  model. An invocation is a request whose outcome is an exit status, standard output, standard error and
  the files changed.

What does not fit is the word "network" in ADR 0003, and the parts built on it: a `service` block whose
readiness means "every port accepts a connection" (ADR 0013), the runner's `Sut::connect`, and protocol
adapters that assume a byte stream to a port.

ADR 0004 also matters here. It rejected dogfooding as the framework's *verification*, because "a bug in the
runtime can hide bugs in the runtime". That argument still stands. Testing `pbt` with `pbt` is a use of the
framework, not a replacement for the corpus.

## Options considered

1. **Stay network-only.** A CLI is tested by wrapping it in a small HTTP server written for the purpose.
   Nothing changes in the framework. But the wrapper is test code in some language, which the reviewer
   must also read, it hides the CLI's real interface (arguments, exit codes, streams), and file effects
   are reported against the wrapper, not the CLI.
2. **Non-interactive command-line programs as a second kind of SUT.** One action is one invocation: the
   framework provides the arguments, environment, standard input and working directory, and observes the
   exit status, standard output, standard error, the files changed, outbound connections and resources.
   The program runs inside the same virtualization layer and under the same runtime. Programs that
   interact through a terminal are left out.
3. **As option 2, including interactive programs**: REPLs, prompts and full-screen terminal programs,
   driven through a pseudo-terminal with expect-style exchanges. Much more general, but it brings timing
   (when has the program finished answering?), terminal emulation and partial output into every
   specification, and no corpus entry needs it yet. It can be added later on top of option 2.
4. **A separate, lighter tool for CLIs** that runs them on the host without the virtualization layer.
   Quicker to build, but loses file effects, clock control and reset, which matter more for a CLI than
   for a service, and splits the project into two products with two languages.

## Decision

Option 2, if accepted. The SUT is reached through **its external interface: a network protocol, or its
command line**. This supersedes ADR 0003's restriction to network protocols, and keeps everything else in
it: the SUT is a black box, it runs inside an environment the framework controls, and a specification
never refers to the SUT's internals.

What this decides:

- **A non-interactive invocation is the unit.** It runs to completion, or until a timeout that the
  specification can bound. Its standard input is given in full before it starts. A program that waits for
  a terminal, or reads its input in turn with its output, is out of scope.
- **The outcome of an invocation** is its exit status (or the signal that ended it), standard output and
  standard error as separate streams, the files it created, changed or deleted, and the outbound
  connections it made. A specification must be able to check each of these against the model, including
  the contents of files, not only their paths.
- **State lives in the environment.** Between invocations of one test case, the filesystem (and any
  mocked external service) persists. Between test cases, it is reset by the same snapshot restore as a
  service. The specification must be able to set up files before an invocation, including generated ones,
  because a CLI's main input is often a file.
- **It runs where a service runs.** In the guest, from an OCI image with optional `layer`s (ADR 0010,
  ADR 0013), through the guest agent; or, with `--no-isolation`, as a host process in a fresh temporary
  directory for each test case. Without isolation, file effects are limited to that directory, and the
  report says so, as it does for a service.
- **A specification describes one SUT,** a service or a command-line program. A CLI that talks to a
  service is tested with that service mocked, as a service's dependencies are.
- **Readiness** does not apply. The VM is saved once the root filesystem is prepared, before any
  invocation.
- **Protocol adapters are not all network adapters.** The adapter interface (an open question) must allow
  an adapter whose transport is the guest agent's control channel rather than a forwarded port.

What is **not** decided here, and gets its own ADR when the work starts:

- **The syntax.** How a specification names the program, writes an invocation, gives standard input,
  sets up files and checks the outcome. Per ADR 0011 it is designed with the corpus entry that needs it,
  written out in full as the worked example.
- **Whether the `service` block is renamed or gets a sibling** for programs that are not services. That
  is part of the syntax decision.

### Order of work

1. **A corpus entry first** (ADR 0004): a small command-line program that keeps its state in a file, with
   planted bugs whose expected outcomes include a wrong exit status, wrong output on the wrong stream, and
   a wrong or missing file effect. The syntax ADR is written against it.
2. **The guest agent's `Run`** gains what an invocation needs: standard input, standard error kept
   separately from standard output, a timeout, writing files before a run, and reading file contents after
   it. Today it inherits standard error and keeps only standard output.
3. **`pbt` tests `pbt check` and `pbt fmt`.** The `pbt` under test is built for the guest
   (`aarch64-unknown-linux-musl`) and added to a base image with `layer`. The `pbt` that runs the tests is
   a separate build, preferably a pinned release once one exists, so that a bug in the version under test
   is less likely to hide itself. The corpus stays the framework's acceptance suite; these specifications
   do not count toward it.
4. **`pbt run` is tested later, if at all.** Inside the guest it would need either nested virtualization or
   `--no-isolation` with the service's runtime in the image. Its exit codes can be tested with
   `--no-isolation` and a trivial service; testing it in VMs is left open.

## Consequences

- The framework covers command-line programs, which agents write as often as services, and `pbt` gains
  specifications of its own behaviour that a human can review.
- File effects become a main source of checks rather than an expectation on the side, so the guest agent's
  file observation has to report contents, and its accuracy matters more.
- Each invocation is a process start inside an already running guest, without a restore, so a test case
  of many invocations costs little more than one of a few requests. A CLI that starts slowly (an
  interpreter, the JVM) pays that start on every invocation, because restore cannot skip it as it does for
  a service.
- The adapter interface question gains a constraint: not every transport is a stream to a port.
- `pbt`'s generation of its own inputs (specifications) needs structured generation that the DSL does not
  have yet. Until then, tests of `pbt fmt` and `pbt check` draw from the corpus specifications and from
  text and small edits of them. This adds weight to the open question on the generation language.
- If accepted: ADR 0003's status line records that it is superseded by this record; the README's
  description of the SUT, the protocol adapter concept and the architecture diagram change to include
  command-line programs; and the open question on command-line programs is removed.
- New open questions if accepted: interactive programs (option 3); whether a specification may describe a
  CLI and the service it talks to together; how to test `pbt run` inside the guest.
