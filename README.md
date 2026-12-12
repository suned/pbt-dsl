# pbt-dsl

A framework for **specifying and verifying networked software at a high level of abstraction**, built on
property-based testing (PBT) and stateful property-based testing.

You describe *what* a service should do: the data it accepts, the state it keeps, the invariants it upholds,
the resources it may use and the side effects it may have. The framework runs the service in a controlled,
virtualized environment, sends it generated requests over its network interface, checks every response and
observed effect against the specification, and shrinks any failure to a minimal reproducing case.

> **Status:** early implementation. A first vertical slice (PBT runtime, HTTP client and plain-process
> runner) catches every planted bug in the first reference service, and does the same with every test case
> in a microVM on macOS, and with Firecracker on Linux ([ADR 0007](docs/adr/0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
> [ADR 0010](docs/adr/0010-package-suts-as-oci-images.md)). Specifications can make time pass, and the
> framework sets the service's clock to match ([ADR 0020](docs/adr/0020-time-in-the-dsl.md)). They can
> also state the files a request changes and the requests it sends, which the framework observes in the
> VM ([ADR 0021](docs/adr/0021-effects-in-the-dsl.md)), draw structured and invalid request bodies
> ([ADR 0028](docs/adr/0028-generate-structured-and-invalid-input.md)), and bound the time a request or an
> effect takes and the memory the service may hold ([ADR 0030](docs/adr/0030-resources-in-the-dsl.md)). Services
> can be spoken to over HTTP or GraphQL, with GraphQL subscriptions held open across actions, through
> protocol adapters the framework declares as data
> ([ADR 0032](docs/adr/0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
> [ADR 0033](docs/adr/0033-graphql-in-the-dsl.md), [ADR 0034](docs/adr/0034-graphql-subscriptions-in-the-dsl.md)).
> A specification can describe several services that run together, each in a VM of its own
> ([ADR 0041](docs/adr/0041-run-several-services-together.md)), services deployed as AWS Lambda
> functions ([ADR 0043](docs/adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
> [ADR 0044](docs/adr/0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md)), and infrastructure
> such as DynamoDB run from its own image beside them, its resources created by a setup program
> ([ADR 0045](docs/adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)).
> Read [`AGENTS.md`](AGENTS.md)
> before contributing, and check [`docs/adr/`](docs/adr/) for what has been decided.

## Why

The project is built first and foremost for developers who work with coding agents. When an agent writes
the code, a human still has to know that the code does what was intended. pbt-dsl moves that review from
the code and its tests to the specification: the agent writes and maintains a specification in the DSL,
the framework checks the service against it, and the human reviews the specification. The DSL is
therefore designed to be read: a specification should make the intended behaviour clear at a glance
([ADR 0011](docs/adr/0011-form-of-the-dsl-and-its-model-language.md)).

Example-based tests check the cases someone thought of. Property-based tests check *rules* against many
generated cases and report the smallest one that breaks a rule. Stateful PBT extends this to systems with
memory: it generates *sequences* of operations, runs them against both the real system and a simple model,
and reports when the two disagree.

Most PBT tools work inside one process and one language. pbt-dsl targets the service as a black box, reached
over the network, so that:

- the specification does not depend on the language or framework the service is written in;
- the same specification can verify a rewrite, a new version, or a competing implementation;
- the framework can observe and control what the service does *around* its responses: files it writes,
  hosts it contacts, time and memory it uses, and how it behaves when the clock moves or a dependency
  fails.

## Concepts

| Term | Meaning |
|---|---|
| **System under test (SUT)** | The software being verified. It is started by the framework and reached only through a network protocol. |
| **Protocol adapter** | Turns abstract operations into wire requests and parses responses. HTTP and GraphQL come first. |
| **Generator** | Describes a space of input values and how to draw from it. |
| **Property** | A rule that must hold for every generated input, such as a round trip or "never returns 5xx". |
| **Model** | A simplified, executable description of the SUT's state used by stateful tests. |
| **Action** | One operation in a stateful test: a request, the expected response, and the model's state afterwards. |
| **Invariant** | A rule that must hold after every action, checked without disturbing the SUT: on the model, and later on its effects and resources. |
| **Effect expectation** | What the SUT may or must do outside its responses: file access, outbound network calls. |
| **Resource bound** | Limits on latency, CPU time, memory or similar, per request or per run. |
| **Environment control** | Things the framework sets for the SUT: the clock, mocked external services, injected faults. |
| **Shrinking** | Reducing a failing input or action sequence to a minimal case that still fails. |
| **Stand-in specification** | A specification of another service written only to imitate it, restating what one specification needs of that service, as opposed to the service's own specification, which tests it. Nothing checks a stand-in against the service it restates. |
| **Stand-in producer** | An action of one specification that puts what another service puts in production, such as an action that puts `UserCreated` in place of the service that signs users up. Nothing checks what it puts against that producer's own specification yet. |

## Architecture

The framework has four main components. Their boundaries are meant to stay stable while their insides change.

```
            ┌──────────────────────────── specification (DSL) ────────────────────────────┐
            │  generators · properties · models & actions · invariants · resource bounds   │
            │  effect expectations · environment setup (clock, mocks, faults)              │
            └───────────────────────────────────────┬──────────────────────────────────────┘
                                                     │ compiled to
                                                     ▼
┌───────────────────────────────── PBT runtime ─────────────────────────────────┐
│  generation · stateful action sequencing · shrinking · seeds & replay          │
└───────────────┬───────────────────────────────────────────────▲───────────────┘
                │ operations                                    │ responses + observations
                ▼                                               │
┌──────────── protocol adapters ────────────┐                   │
│   HTTP · GraphQL · (later: gRPC, …)       │                   │
└───────────────┬───────────────────────────┘                   │
                │ wire requests                                 │
                ▼                                               │
┌──────────────────────────── virtualization layer ────────────┴────────────────┐
│  runs the SUT in isolation · records file & network activity · measures time   │
│  and memory · controls the clock · serves mocked external services · resets    │
│  state between test cases                                                      │
│                         ┌───────────────────────┐                              │
│                         │  system under test    │                              │
│                         └───────────────────────┘                              │
└───────────────────────────────────────────────────────────────────────────────┘
```

### 1. Virtualization layer

Runs the SUT in a controlled environment so the framework can:

- **observe side effects**: file system and network activity, to check against effect expectations;
- **measure resources**: wall-clock time, CPU time and memory, per request and per run;
- **control the environment**: set and advance the clock, constrain resources, inject faults;
- **mock external services**: intercept outbound traffic and answer it from the specification;
- **reset state**: return the SUT to a known state between test cases, which shrinking depends on.

The isolation mechanism (containers, microVMs, syscall interception or a combination) is not decided yet.

### 2. PBT runtime

Generates data, runs properties and stateful action sequences, and shrinks failures. It needs:

- reproducible runs from a seed, and replay of any recorded failure;
- shrinking that works across action sequences and generated data together;
- awareness that every test case is expensive, because each one is real network round trips against a
  real process.

### 3. Declarative DSL

The surface users write. It must be able to express:

- data generators, including ones derived from API schemas such as OpenAPI or a GraphQL schema;
- stateless properties over requests and responses;
- stateful models, actions with preconditions and postconditions, and invariants;
- expected resource requirements and timeouts;
- expected and forbidden side effects;
- environment setup: clock behaviour, external service mocks and faults.

The DSL is an external language of the project's own, designed for humans to read and agents to write
([ADR 0011](docs/adr/0011-form-of-the-dsl-and-its-model-language.md)). Its syntax is decided per corpus
entry: version 1 for `corpus/kv-store` ([ADR 0012](docs/adr/0012-syntax-of-the-dsl-version-1.md)), and
version 2 for `corpus/accounts` ([ADR 0015](docs/adr/0015-syntax-of-the-dsl-version-2.md)), time for
`corpus/sessions` ([ADR 0020](docs/adr/0020-time-in-the-dsl.md)), effects for `corpus/attachments`
([ADR 0021](docs/adr/0021-effects-in-the-dsl.md)), structured and invalid input for `corpus/orders`
([ADR 0028](docs/adr/0028-generate-structured-and-invalid-input.md)), resources for `corpus/canvases`
([ADR 0030](docs/adr/0030-resources-in-the-dsl.md)), GraphQL for `corpus/projects`
([ADR 0033](docs/adr/0033-graphql-in-the-dsl.md)), subscriptions for `corpus/rooms`
([ADR 0034](docs/adr/0034-graphql-subscriptions-in-the-dsl.md)), several services for `corpus/shop`
([ADR 0041](docs/adr/0041-run-several-services-together.md)), and infrastructure run from its own image for
`corpus/notes` ([ADR 0045](docs/adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)). The language as it is today is described in [`docs/language.md`](docs/language.md).

### 4. Protocol adapters

Translate between abstract operations and the SUT's wire protocol. HTTP and GraphQL are built in. An adapter
is a two-way codec that does no I/O of its own ([ADR 0026](docs/adr/0026-write-protocol-adapters-in-rust-as-two-way-codecs.md)),
and declares its request form, fields and settings as data, so the parser, checker and interpreter need no
change for a new protocol ([ADR 0032](docs/adr/0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md)).
GraphQL is layered on HTTP. A request may instead open a session that stays open across actions, such as a
GraphQL subscription over a WebSocket; its adapter then gives a codec with state, which the framework
keeps and feeds what it reads ([ADR 0034](docs/adr/0034-graphql-subscriptions-in-the-dsl.md)). How adapters
the framework does not ship are loaded is still open.

## Repository layout

```
README.md            this file: what the project is and how it is built
AGENTS.md            working agreement for coding agents (CLAUDE.md points here)
devbox.json          development dependencies and project scripts (devbox.lock pins them)
rust-toolchain.toml  the pinned Rust toolchain and its targets (ADR 0009)
flake.nix            installs `pbt` with its VM driver and guest (ADR 0080; flake.lock pins its inputs)
Cargo.toml           Rust workspace
.github/workflows/   CI: the guest, the probe tests, and a job for each corpus entry, with and without VMs (ADR 0074)
crates/
  pbt-runtime/       generation, stateful action sequences, choice-sequence shrinking (ADR 0008)
  pbt/               the `pbt` command and the library behind `pbt run` (ADR 0014)
  pbt-dsl/           the specification language: parser, checker, interpreter, formatter, protocol adapters
  pbt-http/          HTTP/1.1 as a codec in both directions, used by the `http` protocol adapter
  pbt-imitation/     the interface an imitation of infrastructure implements (ADR 0037, 0078)
  pbt-sqs/           Amazon SQS, imitated against that interface only
  pbt-eventbridge/   Amazon EventBridge, imitated against that interface only: rules, patterns and targets (ADR 0047)
  pbt-api-gateway/   Amazon API Gateway in front of Lambda functions, imitated: REST APIs with mocks, gateway responses and Cognito authorizers, HTTP APIs with JWT authorizers, WebSocket APIs and the Management API (ADR 0048)
  pbt-cognito/       Amazon Cognito user pools, imitated against that interface only: users, sign-in, tokens and forged ones (ADR 0049)
  pbt-tls/           the run's certificate authority, and TLS for imitations at an https:// address (ADR 0049)
  pbt-runner/        runs the SUT as a plain process, without isolation
  pbt-lambda/        the AWS Lambda platform: execution environments, function URLs, event sources, payload formats 1.0 and 2.0, and API Gateway's HTTP and WebSocket API events (ADR 0043)
  pbt-lambda-runtime/ the Lambda Runtime API, served on the host and by the guest agent in a VM (ADR 0044)
  pbt-vm/            runs the SUT in a microVM: VM driver, guest agent and network (ADR 0007)
  pbt-image/         turns a SUT's OCI image into read-only EROFS layers for the VM (ADR 0010)
  pbt-vmm/           the VM driver: Virtualization.framework on macOS (must be signed), Firecracker on Linux (ADR 0073)
  pbt-net/           the VM's network: connection log, name resolution, endpoints and other services (smoltcp)
  pbt-agent-proto/   messages between the framework and the guest agent
  pbt-corpus/        the corpus acceptance tests
guest/               the guest image: its own Cargo workspace, built for Linux (musl) on the host's architecture
  agent/             the guest agent, /init of every VM
  build.sh           builds the kernel, the initrd and the empty disk for a service's files into guest/out/
corpus/              reference services with planted bugs, the framework's acceptance suite
  README.md          the list of entries and how to check them
  kv-store/          in-memory key-value store over HTTP (Python), specified in kv-store.pbt
  accounts/          bank accounts over HTTP with JSON bodies (Python), specified in accounts.pbt
  sessions/          session tokens that expire (Python), specified in sessions.pbt; needs a VM for its clock
  attachments/       blobs on disk and a webhook (Python), specified in attachments.pbt; its bugs show only in effects
  orders/            orders as nested JSON documents (Python), specified in orders.pbt; its bugs need structured input
  canvases/          canvases of pixels (Python), specified in canvases.pbt; its bugs show only in time and memory
  deposits/          deposits paid through a payment provider with webhooks (Python), specified in deposits.pbt with the provider imitated from provider.pbt
  projects/          projects and tasks over GraphQL (Node, Apollo Server), specified in projects.pbt; its bugs need GraphQL's data and errors
  rooms/             chat rooms over GraphQL (Node, Apollo Server, graphql-ws), specified in rooms.pbt; its bugs show only in subscriptions
  fulfilment/        a warehouse fed by an SQS queue (Node, AWS SDK v3), specified in fulfilment.pbt; its bugs need an imitated queue
  shop/              three services that call each other (Node and Python), specified in shop.pbt; its bugs show only across services, or in each service's own specification, with the others imitated
  referrals/         two AWS Lambda functions and two services they use (Go, aws-lambda-go), specified in referrals.pbt; its bugs show only on Lambda
  notes/             notes in DynamoDB, run from DynamoDB Local's image (Node, AWS SDK v3), specified in notes.pbt; its bugs need DynamoDB itself
  loyalty/           orders and a loyalty function that talk through an EventBridge bus (Go), specified in loyalty.pbt; needs a VM for its clock
  notices/           functions behind API Gateway's REST and WebSocket APIs, with Cognito tokens (Node), specified in notices.pbt; needs VMs
  probe/             the virtualization probe program (C and Go)
docs/
  adr/               architecture decision records: one numbered file per decision
    README.md        how to write an ADR, plus the index of all ADRs
    template.md      template for new ADRs
  language.md        the specification language as it is today: the reference for writing .pbt files
  open-questions.md  undecided questions that need an ADR
scripts/
  new-adr.sh         creates the next numbered ADR from the template
  build-vmm.sh       builds the VM driver, and signs it on macOS
  linux.sh           runs a devbox command in the Linux VM, on a copy of the working tree (ADR 0072)
  test-entry.sh      checks one corpus entry, with plain processes or in microVMs, as CI does (ADR 0074)
  linux-vm.yaml      the Lima VM for developing and testing on Linux from macOS
  awake.sh           runs a command keeping a Mac awake and its screen unlocked, for the VM tests
  measure-request-times.sh     records request and CPU times of the time-bound corpus entries in microVMs
  summarise-request-times.py   compares those times across variants, hosts and conditions
```

The framework is written in Rust ([ADR 0002](docs/adr/0002-implementation-language-rust.md)).
Specifications are `.pbt` files in the DSL ([`docs/language.md`](docs/language.md)), such as
`corpus/kv-store/kv-store.pbt`, `corpus/accounts/accounts.pbt` and `corpus/sessions/sessions.pbt`. A specification's `service` block says how its service is set up
([ADR 0013](docs/adr/0013-run-configuration.md)). `pbt run` and the corpus acceptance tests run the SUT
either, on macOS, in a microVM restored from a snapshot for every test case, with the service packaged as
an OCI image ([ADR 0010](docs/adr/0010-package-suts-as-oci-images.md), `devbox run test-vm`), one VM for
each service when there are several ([ADR 0041](docs/adr/0041-run-several-services-together.md)), or as
ordinary processes (`--no-isolation`, `devbox run test-pbt`). A Lambda function in a VM is served the
Runtime API by the guest agent ([ADR 0044](docs/adr/0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md)).
A dependency run from its image, such as DynamoDB Local, starts before the services in a VM of its own,
and its setup program creates its resources before they start
([ADR 0045](docs/adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)). `pbt run` given
several specifications runs them together, each service live and checked against its own specification,
and what they send each other against the receiver's
([ADR 0063](docs/adr/0063-run-several-specifications-together.md)).

## Installing

`pbt` installs with nix, on Apple Silicon Macs and on x86_64 and aarch64 Linux
([ADR 0080](docs/adr/0080-install-pbt-with-a-nix-flake.md)), together with its VM driver, the guest and the
tools it runs:

```sh
nix profile add github:suned/pbt-dsl
nix run github:suned/pbt-dsl -- check users.pbt   # without installing
```

The first build downloads Kata Containers' release, about 1 GB, for the guest kernel. On Linux, running VMs
needs the same access to `/dev/kvm` and `/dev/userfaultfd` as in development (see below). `PBT_VMM` and
`PBT_GUEST` still override the driver and guest the package points at.

## Development environment

All development dependencies are managed with [devbox](https://www.jetify.com/devbox) on top of nix
([ADR 0005](docs/adr/0005-manage-development-dependencies-with-devbox.md)). Install nix and devbox, then
run commands through devbox:

```sh
devbox shell              # a shell with every project tool on PATH
devbox run test-pbt       # the PBT framework: Rust tests, corpus acceptance with plain processes, test-corpus
devbox run test-vm        # the corpus acceptance tests with every test case in a microVM (macOS only)
devbox run test-corpus    # check that every corpus entry behaves as its expected.json says
devbox run test-entry kv-store     # one corpus entry with plain processes, as CI checks it
devbox run test-entry kv-store vm  # the same entry with every test case in a microVM
devbox run measure-shrinking  # how each corpus bug shrinks over 10 seeds (PBT_MEASURE_SEEDS), with plain processes
devbox run measure-request-times  # request and CPU times of the time-bound corpus entries in microVMs, alone, restoring ahead and on a busy host
devbox run lint           # rustfmt and clippy, including the guest crate, and the layout of every .pbt file
devbox run build-guest    # build the guest kernel, initrd and disk into guest/out/
devbox run build-vmm      # build the VM driver, and sign it on macOS
devbox run test-virt      # the virtualization layer's probe tests in real VMs: clock, files, network, timings
devbox run linux test-virt  # any of these on Linux, in a Lima VM (macOS; see below)
```

On macOS, `devbox run linux <script>` and `devbox run linux -- <command>` run on Linux, in a Lima VM with
nested virtualization, which the Firecracker VM driver needs
([ADR 0072](docs/adr/0072-develop-and-test-on-linux-in-a-lima-vm-on-macos.md)). It needs an M3 or later
chip and macOS 15 or later. The first run creates the VM (`pbt-linux`, 8 GiB of memory). Every run copies
the working tree into it first, so edit on the Mac. Stop the VM with `devbox run -- limactl stop pbt-linux`.
On a Linux host, the Firecracker driver needs read and write access to `/dev/kvm` and `/dev/userfaultfd`,
and unprivileged user namespaces
([ADR 0073](docs/adr/0073-run-firecracker-unprivileged-in-namespaces-of-the-vm-driver.md),
[ADR 0075](docs/adr/0075-load-a-restored-firecracker-vms-memory-before-it-runs.md)).

The `pbt` command ([ADR 0014](docs/adr/0014-command-line-interface.md)) checks, formats and runs
specifications. `pbt run` in a VM needs the guest and the signed VM driver (`devbox run build-guest` and
`devbox run build-vmm`). While it runs VMs it keeps the Mac awake with its display on (`caffeinate -d -i`):
once the screen locks, macOS refuses to restore a VM.

```sh
devbox run -- cargo run -q -p pbt -- check corpus/kv-store/kv-store.pbt
devbox run -- cargo run -q -p pbt -- fmt corpus/kv-store/kv-store.pbt          # rewrite in canonical layout
devbox run -- cargo run -q -p pbt -- fmt --check corpus/kv-store/kv-store.pbt  # only report
devbox run -- cargo run -q -p pbt -- run corpus/kv-store/kv-store.pbt          # in microVMs (macOS)
devbox run -- cargo run -q -p pbt -- run corpus/kv-store/kv-store.pbt --no-isolation --free-ports
devbox run -- cargo run -q -p pbt -- run users.pbt people.pbt                  # several together (ADR 0063)
```

With `--no-isolation` the service's `command` runs on the host. A `workdir` inside a `layer`'s path, such
as kv-store's `/sut`, becomes that layer's directory on the host. A relative `workdir` is relative to the
specification's directory. A specification that uses time, such as `sessions.pbt`, needs the VM's clock and
cannot run with `--no-isolation`; nor can one that expects effects, such as `attachments.pbt`. Without
isolation, effects are not checked at all, and the report says so.

It exits with 0 when the specification holds, 1 on a violation, 2 when the specification or command line
is wrong, and 3 when the service could not be set up.

To see where a run's time goes, set `PBT_TIMINGS=1`: `pbt run`, and each corpus test, then print the time
spent in each phase of a test case (setting up, each action, waiting for the services and imitations,
tearing down), in each step of restoring a VM, and in each shrinking pass, with its runs and successes.

To see how long requests take and how much of that the service spent on a CPU, set `PBT_REQUEST_TIMES` to a
file: each request then appends a JSON line with its time, the CPU time the service used in the guest, and
when each effect line first matched. While it records, time bounds are measured but not enforced, and a
step waits for its effect lines `PBT_REQUEST_TIMES_SLACK` times their bounds (default 10).
`devbox run measure-request-times` records the corpus entries with time bounds this way, alone, while VMs
are restored ahead and on a host with every CPU busy, into `target/request-times/`, and
`scripts/summarise-request-times.py target/request-times/*.jsonl` compares the correct services with their
slow variants. The `request-times` workflow, run by hand, does the same on CI and keeps the files.

While a test case runs, the VMs of the next three are restored and left paused, so that a test case
rarely waits for its own; at most a quarter of the cores' worth of VMs restore at once
([ADR 0076](docs/adr/0076-restore-the-next-test-cases-vms-while-one-runs.md)). `PBT_RESTORE_AHEAD` sets
how many test cases ahead, 0 to restore each as it starts, and `PBT_RESTORE_LIMIT` how many VMs at once.

After a run that passes, it shows how many of the test cases applied each rule of each action, of the
specification and of each dependency described by a specification, so that a rule no test case reached
shows 0 ([ADR 0056](docs/adr/0056-report-which-rules-a-run-reached.md)).

After a failure, it shows under each step of the shrunk case the last 20 lines each service, function and
dependency run from its image wrote while that step ran, and what they wrote while starting before the
first step. All of it is written to a file per process, in a directory the report names
([ADR 0079](docs/adr/0079-show-each-service-s-output-for-the-shrunk-case-step-by-step.md)).

Actions are drawn among those that can run. A test case that applies a rule no earlier one applied is kept,
and half of the later test cases replay one of those kept and go on from where it ended, so that a journey
of many dependent steps is reached step by step; `--max-steps` counts only the steps after what is
replayed ([ADR 0057](docs/adr/0057-build-on-test-cases-that-reached-a-rule-first.md)).

Before the first test case, a search of the specification's model alone, without the services, finds a
short sequence of actions that applies each rule of its actions. The first test cases that start afresh
replay those sequences, the longest first, and go on at random from where each ends; their steps do not
count towards `--max-steps` either. The report says how many rules the search found a path to and which
actions the model could not follow, such as one that reads a dependency's state, and marks a rule it found
no path to, `(no path in the model)`, and one whose path did not apply it when replayed, `(its path did not
apply it)` ([ADR 0058](docs/adr/0058-search-the-model-for-a-path-to-each-rule.md)). The search plays a service
that does what the specification says, with the imitations of its dependencies, and draws up to 20,000
sequences however long they take, so that a run is the same from its seed on any machine, stopping once
every rule has a path.

`pbt simulate` runs the same search on each specification given, with no service set up, and checks the
specification's invariants after each of its steps: one the model breaks is a mistake in the
specification, reported with the steps that break it and exit code 2. `--sequences` bounds the search
(20,000 by default) and `--seed` repeats one
([ADR 0078](docs/adr/0078-check-the-specification-s-model-for-invariants-it-breaks.md)).

## Decisions and design records

Architectural decisions and significant design choices are recorded as **ADRs** in [`docs/adr/`](docs/adr/).
Unresolved questions are tracked in [`docs/open-questions.md`](docs/open-questions.md) until an ADR settles
them. To start a new record, run:

```sh
scripts/new-adr.sh "Short title of the decision"
```

See [`docs/adr/README.md`](docs/adr/README.md) for the process.
