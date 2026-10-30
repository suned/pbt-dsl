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
  SUT's sandbox, mocked, or both? [ADR 0010](adr/0010-package-suts-as-oci-images.md) packages the SUT itself
  as an OCI image; how its dependencies are packaged is still open.
  [ADR 0017](adr/0017-test-services-that-depend-on-other-services.md) proposes running them together or
  imitating them from their own specification.
  [ADR 0025](adr/0025-control-the-service-s-infrastructure-within-its-contract.md)
  proposes treating each piece of infrastructure as choices within its contract: the framework is it,
  imitates it, or runs it and controls it from outside.
- **Local images.** How to test an image that is not in a registry (an OCI layout directory, or a local
  container daemon's images), so that developing a service does not require pushing it.
  [ADR 0010](adr/0010-package-suts-as-oci-images.md) reads images from a registry, and
  [ADR 0013](adr/0013-run-configuration.md)'s `layer` is the workaround for now.
- **TLS to the service's dependencies.** [ADR 0021](adr/0021-effects-in-the-dsl.md) matches a connection to
  port 443 by its destination only. Reading the request inside it needs the service to trust a
  certificate authority the framework controls: added to the image's trust store, passed by environment
  (`SSL_CERT_FILE` and its equivalents per runtime), or not at all for runtimes that pin their roots.
- **Resource measurement precision.** What "memory" means (RSS, peak, cgroup accounting), and how to keep
  measurement noise from causing flaky resource-bound failures.
- **Replicas.** How a service runs as several replicas sharing state, and how requests are routed to them
  as a choice ([ADR 0025](adr/0025-control-the-service-s-infrastructure-within-its-contract.md)):
  several processes in one VM first, one VM each later. Replicas restored from one saved state share its
  random-number state and so draw the same ids; each needs fresh entropy after a restore (vmgenid, or the
  agent reseeding the kernel), or a saved state of its own.
  Related: an offset per replica's clock, and restarting one replica.
- **Message queues.** Which broker protocol the framework imitates first (ADR 0025's second way): small
  ones (SQS over HTTP, NATS, Redis streams) or the ones services most use (AMQP, Kafka), and which part of
  each, as far as client libraries use it.

## PBT runtime

- **Concurrency testing.** Whether to support parallel command execution with linearizability checking, and
  when. Known options, from nearest to furthest: parallel branches after a sequential prefix, checked by
  searching for an order of the requests that the model accepts (Wing and Gong, Porcupine), repeated
  because a race shows only sometimes, also while shrinking; the framework choosing when the service's
  requests and outbound answers are delivered (ADR 0025); pausing the service's threads at system calls
  inside the guest and releasing them in a chosen order (probabilistic concurrency testing); and, as an
  upper bound, a deterministic hypervisor. Undecided with it: drawing `one of` and `earlier` arguments
  while the model's state depends on an order not yet known, attributing effects to requests that
  overlap (ADR 0021), `now` within a parallel branch (ADR 0020), and reporting a request that never
  completes as a deadlock. Replicas (ADR 0025) make in-process locks ineffective and race windows wider.
- **Determinism and replay.** Whether a failure artifact must also record the environment (clock, mock
  responses) on top of the seed and choice sequence that
  [ADR 0008](adr/0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md) requires, and how to replay a
  failure when the SUT itself is nondeterministic.

## DSL

- **Schema import.** Deriving generators and baseline properties from OpenAPI and GraphQL schemas.
- **Generation language.** How specifications describe data beyond `text`, `text matching`, `earlier` and
  `or` (ADR 0012), and `integer between` and `one of` (ADR 0015): fixed lists of values, boundary values,
  weights, invalid inputs, and structured data such as JSON. Rules over every response, such as "no
  `5xx`", belong here too: they matter once responses are not stated one by one, as with invalid inputs
  ([ADR 0019](adr/0019-check-invariants-after-every-action.md)). The framework already favours boundary
  values of integers on its own (ADR 0018); a specification cannot ask for them. Swarm testing was measured
  and not adopted for now (ADR 0018). `corpus/orders` is the target: each of its bugs needs a request body with a
  particular structure (an array at a length limit, a value of the wrong type, `null`, a field that is not
  allowed, repeated elements, text outside ASCII).
- **Exhaustiveness checking.** Whether the checker reports when an action's `when` rules do not cover every
  value its `random` definitions can produce, using types inferred from those definitions (never written by
  the author). Easy for booleans, membership and fixed lists of values, feasible for regular expressions,
  hard for arbitrary conditions. Related: whether `otherwise` becomes optional once explicit cases are
  checked, and a run-time report of rules that no test case exercised.
- **Forms of time on the wire.** [ADR 0020](adr/0020-time-in-the-dsl.md) converts times and durations to
  whole seconds and Unix seconds with `as`. Still open: milliseconds, ISO 8601 text, the date format of HTTP
  headers and time zones, each as another form after `as`; and `as` in a pattern, to bind a value from the
  wire as a time or duration (`any expires as unix seconds`), when a corpus entry needs it.
- **More control of time.** ADR 0020 starts every test case at a fixed instant and moves time only between
  requests. Open: a start instant chosen by the specification or drawn by the framework (to find date
  bugs); time that passes during a request, such as a request expected to time out; and behaviour that
  happens in the background, without a request, such as a job that deletes expired sessions.
- **Matching text with regular expressions.** Whether `matching /<regex>/`, which draws text in a `random`
  definition, also checks text the service produced. The direction discussed for
  [ADR 0021](adr/0021-effects-in-the-dsl.md): `<text> matching /<regex>/` as a condition, so a value inside
  a JSON body is bound with `any` and tested in `where`, as every condition is (ADR 0015); the same for a
  name bound in a file path; and `text matching /<regex>/` in place of a whole body or a file's contents, as
  in a `random` definition. A match covers the whole text, captures do not bind, and drawing and matching
  share one dialect, which matching needs extended with negated classes. It is what makes part of a text
  (a line in a log) and values with a known shape (tokens, ids) checkable. A corpus bug that only it
  catches is needed, such as a log line written without its newline.
- **Addressing services.** How a request names where it goes, and whether a file can declare several
  services. The direction discussed: a destination is always `<host>:<port>`. For a service declared in the
  file, the host is its name and the port one of its port names, as in `request http PUT "/…" on
  attachments:api`; for anything else it is a literal host name or address, as in
  [ADR 0021](adr/0021-effects-in-the-dsl.md)'s `expect http POST "/events" on "hooks.test:80"`. Both
  use `on` today, the request line since [ADR 0012](adr/0012-syntax-of-the-dsl-version-1.md); `to` may
  read better for a host and a port, and if so both change to it together. With services named, a file
  can declare several, and one service can expect a request to another in the same file
  (`on hooks:api`), which is how [ADR 0017](adr/0017-test-services-that-depend-on-other-services.md)'s
  services running together would be written. Related to naming values below: with `<service>:<port>`, a
  port name is part of a service's address rather than a value the specification names for itself, which
  bears on whether port names stay in the `service` block.
- **Naming values.** Whether a specification can give a value a name once and use it in several places,
  like a local variable or a constant: a destination several actions expect a connection to
  ([ADR 0021](adr/0021-effects-in-the-dsl.md) writes it in each), a path prefix, a limit. Undecided:
  where such a name is declared and what it may stand for (a literal only, or an expression over the
  model), and how it differs from a `state` that never changes.

  The port names of [ADR 0013](adr/0013-run-configuration.md) (`port api = 8080` in the `service` block,
  `on api` in a request, `"{api}"` in `command`) are the same kind of name, and are considered a mistake
  of the same kind that ADR 0021 avoided with endpoints: the number is the service's, but the name is one
  the specification gives a value for its own reading, and belongs in the mechanism that holds named
  values, not in the service's configuration. The framework still needs to know the port, to wait for it
  and to forward requests to it. The ADR on naming values should supersede ADR 0013's port declarations
  (and the `{api}` interpolation, which `--no-isolation --free-ports` relies on) rather than add a second
  way.
- **Answers to the service's requests.** [ADR 0021](adr/0021-effects-in-the-dsl.md) answers every HTTP
  request a service sends with `204 No Content`. A service that needs a real answer (an id from a payment
  service) needs one the specification states, or one an imitated dependency computes
  ([ADR 0017](adr/0017-test-services-that-depend-on-other-services.md)). Related: checking the headers of
  those requests, several requests on one connection, and faults (a timeout, a `5xx`, a refused
  connection).
- **Invariants over the environment.** Conditions on the files the service holds, checked after every
  action, such as "the data directory holds one file for each stored key". ADR 0021 states effects per
  request instead; whether invariants over the environment are also needed is open until a service needs
  them.
- **Allowances for effects.** ADR 0021 is a closed world: every file a request writes must be expected by
  a line of the action. A service that writes logs or caches as a matter of course needs a line in every
  action, unless the specification can allow such effects once for the service (`/var/log/...`).
- **Contents that are not text.** ADR 0021 matches file contents and request bodies as UTF-8 text or JSON.
  Binary contents (images, archives, protocol buffers) match no pattern.
- **Topology.** Where the services, their replicas and the infrastructure between them are declared
  ([ADR 0025](adr/0025-control-the-service-s-infrastructure-within-its-contract.md)):
  in the specification, in a description of the deployment of its own, or imported from files a project
  already has (Compose, Kubernetes manifests), so that it is not stated twice.
- **Settled state.** How a specification states what holds once every pending delivery has been made
  (ADR 0025), rather than after every action as invariants are checked
  ([ADR 0019](adr/0019-check-invariants-after-every-action.md)).
  [ADR 0027](adr/0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md)
  proposes settling as an action the framework chooses, after which such statements are checked.
- **Contracts weaker than one service.** Deployments that intend less than behaving as one service: stale
  reads from a replica within a bound, sessions tied to one replica, eventual consistency (ADR 0025).
  [ADR 0027](adr/0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md)
  proposes, for eventual consistency, checking the set of responses the contract allows after every
  action and convergence after settling. Open with it: how the framework knows a service whose
  asynchrony is internal (a background thread) has settled.

## Protocol adapters

- **Adapter interface.** The boundary between the runtime and adapters, so new protocols (GraphQL, gRPC,
  users' own) can be added without changing the core. The options are to describe protocols in the DSL or
  to write adapters in native code. An adapter is used in both directions: to send requests and read
  responses, and to read the requests the service sends and answer them
  ([ADR 0021](adr/0021-effects-in-the-dsl.md), [ADR 0017](adr/0017-test-services-that-depend-on-other-services.md)).
  [ADR 0026](adr/0026-write-protocol-adapters-in-rust-as-two-way-codecs.md) proposes Rust codecs that
  declare their fields and leave I/O to the framework. Protocols where the service speaks first, or that
  keep a connection open across actions (WebSocket, server push), are not covered by it.
- **The form of a request template.** [ADR 0026](adr/0026-write-protocol-adapters-in-rust-as-two-way-codecs.md)
  proposes that an adapter declares its request syntax as a template the framework parses: fixed words,
  expression slots, choices from a fixed set and optional clauses, each mapped to a declared field, with
  HTTP's request line as HTTP's template. Undecided: exactly which parts a template may have, whether an
  adapter without a template gets a protocol-neutral form over its fields, and how a reader of a
  specification finds out a protocol's form. Public syntax, so it needs an ADR the user accepts.
- **Loading adapters the framework does not ship.** Built into a custom `pbt` from a crate, a separate
  process speaking a message protocol (as language servers do), or a WebAssembly component. A process
  allows any language and survives an adapter crashing; WebAssembly is sandboxed and deterministic but
  needs more machinery. Dynamic libraries are ruled out by ADR 0026, if accepted. Best decided when there
  is a real user protocol to load.
- **Command-line programs as SUTs.** Whether the framework tests non-interactive command-line programs
  (one action per invocation: arguments, input and files in; exit status, output streams and file effects
  out) as well as network services, which would let `pbt` test itself. ADR 0003 allows only network
  protocols. [ADR 0016](adr/0016-test-command-line-programs-as-well-as-network-services.md) proposes it.

## Verification of the framework

- **Languages and runtimes of the reference corpus.** Which languages the reference services and the
  virtualization probe program ([ADR 0004](adr/0004-verify-framework-with-planted-bug-corpus.md)) are
  written in, and when. Non-Rust targets (a static Go binary, glibc and musl binaries, Node, the JVM)
  exercise interception paths that Rust alone does not. Each one adds build and maintenance cost. The first
  entry is in Python ([ADR 0006](adr/0006-layout-of-a-reference-corpus-entry.md)). Which runtimes come next,
  and when, is still open. Packaging is part of the same question: so far every entry adds its source to a
  published interpreter image, and none is a binary built on the host and added with `layer`, or an image
  built for the service. Testing several toolchains and packaging styles side by side, as one effort, may
  serve better than spreading them over entries chosen for other reasons.
- **Services that act on the random values they choose.** Since
  [ADR 0023](adr/0023-draw-one-of-in-the-order-values-entered-the-state.md) a run is reproducible from its
  seed when the service's behaviour does not depend on the random values it chooses. One whose behaviour
  does (a bug that shows only for some tokens) still varies from run to run, unless the guest's random
  number generator is made repeatable.
- **CI platform.** Whether CI that exercises the virtualization layer runs on Linux only, and how
  contributors on macOS run the corpus locally. Depends on the host platform question above.

## Reporting

- **Failure output.** How minimized failures, observed effects and resource measurements are shown, and
  whether there are machine-readable formats for CI.

## Distribution

- **Shipping the VM driver and the guest.** How `pbt run` gets the VM driver (signed on macOS) and the
  guest kernel and initrd on a machine that does not build the project: bundled into the binary, installed
  next to it, or downloaded on first use. [ADR 0014](adr/0014-command-line-interface.md) finds them in the
  development locations, or through `PBT_VMM` and `PBT_GUEST`, until this is decided.
