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
  speed. A saved state also captures what the service's clients were waiting for: a request refused while
  the service started left its SDK backing off in every restore, for over a second per test case in the
  loyalty entry, until
  [ADR 0067](adr/0067-answer-a-request-open-at-the-save-once-the-vm-is-restored.md) answered such a
  request instead. It covers only imitated dependencies: no corpus service was waiting on another service
  or a run dependency when it was saved (measured on 2026-12-01), so the connections closed before a save
  were idle ones, which clients open again without backing off.
- **Host platforms.** Linux-only isolation with a VM on macOS, or native support on several platforms. ADR 0007
  proposes native support: Firecracker on Linux, Virtualization.framework on macOS.
- **Local images.** How to test an image that is not in a registry (an OCI layout directory, or a local
  container daemon's images), so that developing a service does not require pushing it.
  [ADR 0010](adr/0010-package-suts-as-oci-images.md) reads images from a registry, and
  [ADR 0013](adr/0013-run-configuration.md)'s `layer` is the workaround for now.
- **Infrastructure run from an image, without isolation.**
  [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md) runs a dependency
  from its image in a VM, and `pbt run --no-isolation` refuses a specification that has one. Some have a
  host build (DynamoDB Local's jar, which devbox installs), which could run as a host process from a
  `layer`, as a compiled function's host build does
  ([ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)). A process cannot be
  saved, so every test case would start it again and run the setup again, which costs seconds for a
  Terraform setup. Undecided: whether to allow it, and whether a dependency that can reset itself cheaply
  (a fresh process of floci, with the setup's work replayed) makes it worthwhile.
- **TLS to the service's dependencies.** [ADR 0021](adr/0021-effects-in-the-dsl.md) matches a connection to
  port 443 by its destination only. Reading the request inside it needs the service to trust a
  certificate authority the framework controls: added to the image's trust store, passed by environment
  (`SSL_CERT_FILE` and its equivalents per runtime), or not at all for runtimes that pin their roots.
  [ADR 0049](adr/0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md) (proposed) serves an
  imitation at an `https://` address with a certificate authority made for the run, added to the system
  trust store of every VM and to `NODE_EXTRA_CA_CERTS`. Left open with it: reading requests on port 443
  to addresses no imitation is at, runtimes with trust stores of their own (the JVM) or pinned roots, and
  TLS without isolation.
- **How noisy time is in a VM.** [ADR 0030](adr/0030-resources-in-the-dsl.md) bounds the time of
  requests and effects, measured on the host, and confirms a shrunk failure by replaying it. How far the
  time of a request varies between VMs restored from one snapshot, on a loaded host and on the first
  request after a restore, decides how far a bound must be from what the correct service takes. Memory is
  limited, not measured, so it has no such question. Noise also costs shrinking: `canvases`'
  `backtracking-name` takes 700 to 950 of its 1,000 shrink attempts when its VM runs alone, and once, with
  three VMs at a time (`devbox run test-vm`), ran out of them at two steps instead of one; it did again
  while the host showed its screensaver, and reached its minimal case when rerun alone. Of eight runs
  alone on 2026-12-01, on master and on a branch, seven spent all 1,000 attempts and two stopped at two
  steps, so its test holds it to a ratchet of two steps (ADR 0066). A locked screen has
  disturbed VM tests before. Suspected, not measured: macOS throttling background processes while the
  display sleeps (App Nap, timer coalescing), which the VM driver could opt out of by declaring a
  latency-critical activity, or the scripts by running under `caffeinate`. Measured on 2026-12-02: a run of
  the VM suite during which the screen locked took 104 minutes to finish eight entries whose tests report
  22 minutes, and failed three restores on the lock; the next, under `caffeinate -dims`, took 67 minutes
  for all eighteen binaries, whose tests report 67, so `devbox run test-vm` now runs its tests under it on
  macOS (`scripts/awake.sh`). Other ways out, in order of
  cost: measuring that noise (one request replayed alone, beside other VMs, and with the display asleep);
  keeping time-bound corpus tests out of the parallel VM run; accepting, while shrinking, only a candidate
  that exceeds its bound by a margin, so the shrunk case fails every time; and bounding the CPU time the
  guest measures rather than time on the host, for a bug that only computes, which would be public syntax
  (measured on 2026-12-03 and not robust to load; see "CPU time").
  On Firecracker, first requests after a restore were slower than later ones until the driver loaded the
  guest's memory before it runs ([ADR 0075](adr/0075-load-a-restored-firecracker-vms-memory-before-it-runs.md)).
  Restoring the next test cases' VMs while one runs
  ([ADR 0076](adr/0076-restore-the-next-test-cases-vms-while-one-runs.md)) slows `canvases`' steps from
  58 to 80 ms, and two of its eight tests then fail on their 50 ms bounds; time bounds are to be revisited
  as a whole, since they are flaky under load with or without it.
- **How fast the host is.** A bound in a specification is in time on the host, and hosts differ: CI's
  runners are slower than an M-series Mac, so a correct service near its bound passes on one and fails on
  the other (see "Bounds on growth"). One option is a factor a run multiplies every bound by, the same for
  every specification and reported beside the bound it scales; set for each environment (CI's runners),
  or measured when a run starts by timing a fixed workload against a reference host, which costs seconds
  and measures one kind of work only. A factor narrows the gap between a correct service and a slow one:
  `canvases`' `slow-fill` takes at least 200 ms against a bound of 100 ms on a Mac, so a factor of 2 would
  no longer catch it there. It also does not help a bound that should grow with the data. Undecided:
  whether runs scale bounds at all, and how the factor is chosen. `devbox run measure-request-times`
  records, for the correct services and their slow variants, each request's time beside the CPU time the
  service used for it, on one host alone, while VMs are restored ahead and with every CPU busy, and the
  `request-times` workflow does the same on CI. Measured on 2026-12-03, on an M5 Pro Mac and on CI's
  x86-64 runners:
  - CI computes 3 to 8 times slower than the Mac, at the 99th percentile of the CPU a request used:
    creating a canvas 3.1 ms on the Mac and 25 ms on a quiet runner, refusing an invalid name 1.1 ms and
    9.1 ms; Node's first read of a room 13 ms and 68 ms, a new room 2.3 ms and 7.9 ms. With every CPU of the
    runner busy, the same work took about 3.5 times longer again (creating a canvas 88 ms, against its
    bound of 100 ms). One factor does not fit every kind of work: Python's was about 8, Node's 3 to 5.
  - Time a correct service spends off the CPU before it answers, waiting, stays under about 7 ms on every
    host and under every load measured, and `slow-miss`, which retries before it answers, waits at least 80
    times as long as the correct service's slowest, on every host and condition. Effects cannot be split this way, as an effect has no
    CPU reading of its own.
  - On the Mac every planted bug took at least 43 times the correct service's slowest time, under every
    condition. On CI the gaps narrow where the correct service computes before the effect: on a busy
    runner the correct `canvases` reported a new canvas after up to 111 ms, as it creates the canvas
    first, and `batched-capture`'s report after 250 ms was only 2.3 times that. Bounds fail on CI mostly
    because one fixed number cannot sit between correct and slow on hosts this far apart, and on a busy
    runner, for work that computes, barely at all.

  Undecided, and a choice about what a specification says: whether `within` stays a fixed bound, set as a
  generous ceiling (a latency target or a client's timeout) that holds on the slowest host, with "fast" for
  computing stated another way; and that other way, for which bounds relative to the same service's other
  operations, measured in the same run, are the candidate not yet measured. What does not work is in "CPU
  time" and "Bounds on growth". Meanwhile, so that CI passes, `canvases` bounds a `PUT` that succeeds at
  500 ms rather than 100 ms, and the report of a new canvas and its quick requests at 150 ms rather than
  50 ms, except refusing an invalid name, which stays at 50 ms so that `backtracking-name` is caught on a
  fast host; every one of its bugs is still caught.
- **Replicas.** How a service runs as several replicas sharing state, and how requests are routed to them
  as a choice ([ADR 0025](adr/0025-control-the-service-s-infrastructure-within-its-contract.md)):
  several processes in one VM first, one VM each later. Replicas restored from one saved state share its
  random-number state and so draw the same ids; each needs fresh entropy after a restore (vmgenid, or the
  agent reseeding the kernel), or a saved state of its own.
  Related: an offset per replica's clock, and restarting one replica.
- **Message queues.** Which broker protocol the framework imitates first (ADR 0025's second way): small
  ones (SQS over HTTP, NATS, Redis streams) or the ones services most use (AMQP, Kafka), and which part of
  each, as far as client libraries use it.
  [ADR 0025](adr/0025-control-the-service-s-infrastructure-within-its-contract.md) proposes SQS with SNS
  topics first, with DynamoDB Local run beside the service as the first database.
  [ADR 0037](adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md) decides what an
  imitation is, behind an interface users can implement, with SQS first over the AWS JSON protocol and
  `corpus/fulfilment` as its target. Open with it: SQS's older query protocol, which older SDKs speak, and
  how an imitation's conformance check against real infrastructure is run in CI.
- **Functions packaged as archives.** [ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)
  runs AWS Lambda functions by serving the Runtime API to the function's own program, from an image or a
  layer. Undecided: how a function is packaged when its build produces archives and runtime layers rather
  than an image ([ADR 0010](adr/0010-package-suts-as-oci-images.md)), and how a layer that holds a
  compiled function for one operating system only is named (a Linux build in a VM, a host build without
  isolation). Until it is decided, the acceptance tests run `referrals` in VMs from a copy of the entry
  built for Linux ([ADR 0044](adr/0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md)). Joins
  the question on local images.
- **The deployment description as the source of truth.** What a test runs against should be what
  production is provisioned with: table names, keys, indexes and expiry, a queue's FIFO setting and
  visibility timeout, an event source's batch size and partial-failure reporting, a function's timeout and
  memory. Today a specification states them by hand, and they drift from the Terraform that deploys them;
  some bugs live in that drift, such as a queue whose visibility timeout is shorter than its function's
  timeout. [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md) lets a setup
  program run `terraform apply` against infrastructure run from an image, best on the host, with the
  team's own script writing the endpoint override and the outputs. Beyond that, in order of effort:
  - a setup that Terraform is built into: the framework writes the override (endpoints, skipped checks, a
    local backend), runs `init` and `apply` with the targets and variables the specification names, and
    maps `terraform output` onto outputs. Moderate, mostly packaging; worth doing once the script has been
    used in a real project, so that its defaults come from use;
  - **checking** the specification's settings (a `dependency` block's resources, a `platform` block's) against
    Terraform's plan (`terraform show -json`), so that `pbt check` reports a setting that differs from
    what is deployed. Large: a mapping for each kind of resource, values known only after `apply`,
    modules, `count` and `for_each`;
  - **taking** the settings from the plan instead of stating them, which removes them from the
    specification a reviewer reads.

  The direction the project owner prefers for the long term is a fourth way: **applying Terraform to the
  framework's own infrastructure**, the imitations included, so that `apply` creates the queues, rules,
  targets, routes, authorizers, user pools and event sources that `dependency` and `platform` blocks
  state by hand today, and the specification no longer states them. Its cost is a control plane in every
  imitation, answering what the AWS provider calls and reads back, or a plan never settles: describe,
  list and tag operations beside the create ones (SQS's `CreateQueue` and `GetQueueAttributes`,
  EventBridge's `PutRule` and `PutTargets`, API Gateway's resources, methods and deployments, Cognito's
  `CreateUserPool` and `DescribeUserPoolClient`), and Lambda's and IAM's, which every function's module
  touches although the framework runs functions itself. Infrastructure run from an image, such as DynamoDB
  Local, already accepts its provider's calls. Until then, drift between a specification and its
  Terraform is accepted, as in the first specification of a real project's services.

  Undecided: which of these, and when; whether checking or taking is the goal; which part of each
  imitation's control plane is enough for the provider's modules in real use; how a function's
  `aws_lambda_function`, packaged as an archive, maps onto a `service` on `lambda`; and how much of a
  module a local AWS must accept, since a module that also creates networks, certificates and DNS, reads
  remote state or data sources from real accounts, must be split or targeted. Terraform has been under the
  Business Source License since 1.6; OpenTofu reads the same modules, and is the one to ship or download
  if the framework ever does. Joins the question on topology, which already asks whether configuration
  comes from the deployment description.
- **Events the infrastructure makes on the clock.** [ADR 0047](adr/0047-imitate-eventbridge-and-route-between-imitations.md)
  imitates EventBridge's rules and Lambda's asynchronous invocation for events that a service or the
  specification puts. Scheduled rules (`rate(…)`, `cron(…)`) and EventBridge Scheduler make events by
  themselves as the clock passes, which no action creates and so no `new` binds. Undecided: how a
  specification names and delivers them, and how a schedule meets the framework's control of time
  ([ADR 0020](adr/0020-time-in-the-dsl.md)). Database change streams reaching handlers are open with it.
- **Identity providers.** Services that verify the caller's token check its signature against keys
  fetched from the identity provider over HTTPS, at an address derived from configuration that a test
  cannot always change. Testing authentication needs tokens signed with a key the framework controls and
  the provider's key endpoint answered by the framework, which depends on the TLS question above;
  bypassing it, where the service has a trusted-header path, tests authorization only.
  [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md) argues against running
  the provider locally (Cognito in floci) for this: it issues only valid tokens, and the bugs are in the
  tokens a service should refuse, so the framework should issue them, with claims, keys and algorithms
  drawn as values.
  [ADR 0048](adr/0048-imitate-api-gateway-in-front-of-lambda-functions.md) (proposed) has API Gateway's
  Cognito authorizer check tokens against a user pool of an imitated Cognito, and
  [ADR 0049](adr/0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md) (proposed) imitates
  Cognito user pools: tokens from signing in, forged tokens with one defect each chosen and shrunk, and
  the keys served at AWS's own `https://` issuer. Other identity providers (Auth0, Keycloak, Entra ID)
  stay open.
- **Credentials of a function and of infrastructure run from an image.** The Lambda platform gives every
  function fixed credentials of its own ([ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)),
  and a setup program uses whatever its environment has. DynamoDB Local keeps a separate database for each
  access key and region unless it is started with `-sharedDb`, so a function finds none of the tables the
  setup created, and fails on every write, which the report shows only as a message not deleted. A
  service on `server` sets its own key and does not meet this, as `notes` does not. Undecided: whether the
  framework gives functions and setups the same credentials, says so in `language.md`, or leaves it to
  each specification's `command`; and which other emulators scope their data by credentials.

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
- **Finding small memory leaks.** A leak is memory that grows with the number of requests rather than with
  the data the service holds. It is the memory bug that matters most in a long-running service and the
  hardest to see in a short test case, because the noise of garbage collectors (heaps grown and collected
  by policy), allocators (freed memory kept, fragmentation) and lazy initialisation (imports, compiled
  code, pools) is larger than what one request leaks. A feature that finds small leaks would be among the
  most useful the framework could offer.

  What [ADR 0030](adr/0030-resources-in-the-dsl.md) found while settling memory bounds:

  - A memory limit, with a capacity in the model, finds a leak once it reaches the limit within one test
    case: the model says there is room and the service has none. A whole canvas leaked at once does; a few
    bytes a request do not.
  - A bound on the memory retained after each action, in terms of the model, needs slack for all of the
    noise, and so finds only large leaks, with false alarms on runtimes that keep what they free.
  - A bound on the change in memory since the previous action passes freed memory that the allocator keeps
    (a change of 0), but the noise is per action, so each action needs the slack, and the slacks add up: a
    leak smaller than the slack passes every action however long the test case runs. A bound on the level
    allows its slack once, and is the stronger of the two.
  - What can work is **repetition**. Replay a cycle of actions that returns the model to the same state,
    such as a put and a delete, many times. A leak grows with the number of rounds; the noise does not,
    once the first rounds have settled lazy initialisation and the allocator's high-water mark.

  Two ways to tell a leak from noise over the rounds:

  - **Repeat under the limit until it is reached.** No measurement at all: the cycle runs under the
    service's `memory_limit` until the kernel kills the service, which is a `resource` violation as any
    other, or until a number of rounds has passed. A collector that collects under pressure, and an
    allocator that has reached its high-water mark, survive any number of rounds; a leak does not. The
    rounds it takes are the limit's slack divided by the leak per round: a leak of 1 KiB a round against
    2 MiB of slack needs about 2,000 rounds, seconds for requests of a millisecond.
  - **Measure between rounds and look for a trend.** At the same point of each round, ask the kernel to
    reclaim what it can (`memory.reclaim`), and for runtimes that collect only under pressure, apply some
    (briefly lower `memory.high`), then read the anonymous memory. A steady rise from round to round, from a
    later round than the first, is a leak; a collector growing its heap rises in steps and stops. It finds
    a leak in fewer rounds, but needs a rule for a trend, and measurements again.

  Undecided:

  - **Who chooses the cycle.** The framework, by finding a sequence of actions in a generated test case that
    returns the model to a state it was in (the model is a value, so states can be compared), and repeating
    that sequence; or the specification, by naming the actions that form a cycle. Random test cases rarely
    return to a state, so the framework would have to construct cycles, for instance from an action and one
    that undoes it.
  - **When it runs.** After a run that found nothing, as a phase of its own, or only when asked, given what
    many rounds cost in a VM.
  - **How many rounds**, and how many are discarded first.
  - **What the report shows:** the cycle, the rounds run, and either the round at which the service was
    killed or the growth per round. Shrinking would look for the shortest cycle that still leaks.
- **Shrinking a threshold over a sum.** A failure that needs several values to add up past a threshold,
  such as the memory of several canvases against a limit
  ([ADR 0030](adr/0030-resources-in-the-dsl.md)), can stop shrinking at a local minimum. Shrinking lowers
  each value while the case still fails, so it ends with every value just above what the others leave,
  and then no single deletion or lowering still fails: removing one contribution would need another raised,
  which no edit does. `canvases`' `delete-keeps-pixels` ended at four steps, with an extra canvas, until
  deleting runs of commands
  ([ADR 0065](adr/0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md)) removed the extra
  canvas before the others were lowered; it now reaches its three steps, in a VM too. `undo-history` stalls this way on CI's x86-64 runners, where the service is killed at fewer pixels than on macOS: it stopped at four steps, a `fill` of a canvas that does not exist and an extra canvas among them, where a `put` and a `fill` suffice. Hypothesis has a pass for this: lower one
  value while raising another by as much. Open: whether to add one, how it pairs values that belong to
  different steps, and what it costs in a VM. Its acceptance test holds it to the size it reaches, a ratchet
  ([ADR 0066](adr/0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md)), as for
  the other stalls below. `fulfilment`'s `duplicate-reserve` stopped the same way when it was found through
  an order placed twice, and `shop`'s `exact-balance-declined` at a price and balance of 2 instead of 1;
  with seed 0 both now reach their minimal cases. `fulfilment`'s `content-dedup`, found from a path the search of the model found
  ([ADR 0058](adr/0058-search-the-model-for-a-path-to-each-rule.md)), spends its budget at two orders of 2
  and a stock of 8 where 1 and 2 suffice: lowering one quantity alone loses the bug. The order of
  [ADR 0066](adr/0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md) compares
  characters before integers, and the manifest's example names are longer than the shrunk case's, so
  this case counts as no larger than the minimal one. Its test now runs with a seed that reaches the
  minimal case (see "Shrinking steps out of order" below). Open: whether the order
  should compare integers before characters, since a minimal case's strings are only examples (ADR 0006).
  A time bound over a sum of sizes would stall the same way.
  `shop`'s `oversell` stops the same way: found with two units in stock, an order for two and then one
  for one, it would need the stock and the first order lowered at once to reach one unit and two orders
  for one. Its `charge-unit-price` shows a related stall:
  found at a later `get_account`, it cannot reach its smallest case, which fails at the order itself,
  because shrinking keeps only cases that fail the same check
  ([ADR 0008](adr/0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md)), and the balance that
  would move the failure there is the next value down. `deposits`' `late-processing` stalls likewise when
  it is found at `balance`, after the succeeded report was sent again behind the processing one: its
  smallest case fails at `get`, a check of its own.
- **Shrinking steps out of order.** The shrinker deletes, lowers and realigns steps, but never moves one
  earlier. A failure found from a case whose steps are in a different order than its smallest case needs
  stops there: `fulfilment`'s `content-dedup`, found with seed 0 since
  [ADR 0078](adr/0078-check-the-specification-s-model-for-invariants-it-breaks.md) from a case that delivers two
  placements one at a time, stops at six steps, where the minimal case sends both and delivers them in one
  receive. Over seeds 0 to 9 it shrank to its minimal case with 5 of the 9 that caught it; its test uses
  seed 6. Open: whether to add a pass that moves a step earlier, which steps it would try, and what it costs
  in a VM.
- **Deleting a step that a later value refers to.** An `earlier` value is drawn as an index into the values
  drawn so far, so deleting the step that drew one shifts what later choices mean: deleting
  `delete-keeps-pixels`' harmless first step, a `fill` of a canvas that does not exist, turned the steps
  after it into different ones that pass, so it stayed in the shrunk case. Since
  [ADR 0029](adr/0029-shrink-structured-values-by-zeroing-and-realigning-spans.md) that step is deleted,
  but the realigning passes of [ADR 0008](adr/0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md)'s
  shrinker still cover only a few small spans after a deletion. Open: whether shrinking should rewrite later `earlier` choices to keep
  pointing at the same values when it deletes a step, as `one of` keeps its order
  ([ADR 0023](adr/0023-draw-one-of-in-the-order-values-entered-the-state.md)).
- **Shrinking routed deliveries.** What one dependency routes to another (ADR 0047) is routed at the start
  of the next step, with choices of its own, and a delivery from the target names what was routed by its
  handle. Deleting a step changes which events are routed together and which handle a delivery picks, so
  the shrinker can stop at a local minimum: `loyalty`'s `count-not-set` is sometimes shrunk to six steps
  where four suffice, with a carrier's event delivered in a batch with others rather than alone and twice,
  and `award-per-delivery` stopped at nine where seven suffice, which with seed 0 it now reaches. A specification of a real system's referral
  payout, whose failing journey takes nine steps, was shrunk to seventeen, with an event delivered together
  with another and once twice, and with four registrations of a person already registered, which change
  nothing and route nothing; why those were not deleted was not investigated.
  Undecided: whether routing's choices should be drawn per event rather than per step, and whether a
  delivery should name what it picks by something more stable than its position among those ready.
  Failures found from a path the search of the model found
  ([ADR 0058](adr/0058-search-the-model-for-a-path-to-each-rule.md)) start with steps the failure does not
  need, which makes such stalls likelier; [ADR 0065](adr/0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md)
  shrinks `referrals`' `poison-hangs` to its minimal case again, and ADR 0058's shortening `projects`'
  `assignee-email-leak`, while `loyalty`'s `expiry-from-now`, in a VM, still stops at eleven steps where
  seven suffice, its budget of shrink attempts spent. Most of a round's runs go to passes that rarely
  succeed (ADR 0065); putting them after the others shrank some cases to larger ones. `loyalty`'s
  `parcels-over-ten` stops at twelve parcels where eleven suffice, because ADR 0018 orders a length's
  boundary values 1, 12, 2, 11 and shrinking only lowers which one is drawn; ordered by size they shrink
  to eleven, but each change of this kind moves which test case finds a bug first. The acceptance tests
  still judge one seed, but in one order, and hold a known stall to a ratchet; `devbox run
  measure-shrinking` shows how each bug shrinks over ten seeds
  ([ADR 0066](adr/0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md)).
  Measured on the loyalty benchmark, every stall was a command that could be deleted only if the commands
  after it kept their meaning; [ADR 0068](adr/0068-rebuild-a-test-case-without-a-command-while-shrinking.md)
  deletes a command and makes the later ones again as the same commands, which shrinks more seeds to their
  minimal case in fewer runs. Still open: a command's choices before its action take the simplest values
  when it is made again, and a greedy shrink that takes another path can end at a larger case on some
  seeds, since the shrinker's order is over choices while the harness's is over steps first.

- **Determinism and replay.** Whether a failure artifact must also record the environment (clock, mock
  responses) on top of the seed and choice sequence that
  [ADR 0008](adr/0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md) requires, and how to replay a
  failure when the SUT itself is nondeterministic.

## DSL

- **Explicit interpolation.** [ADR 0051](adr/0051-interpolate-strings-the-same-way-everywhere.md) keeps
  `"…"` interpolating everywhere, with `\{` and `"""…"""` for literal braces. Whether interpolation should
  happen only in an explicit format string, such as `f"…"`, with `"…"` always literal; what becomes of
  `"""…"""` then; and how existing specifications move to it.
- **Schema import.** Deriving generators and baseline properties from OpenAPI and GraphQL schemas.
  [ADR 0033](adr/0033-graphql-in-the-dsl.md) reads a GraphQL schema only to check documents, variables and
  `data` patterns, not to draw values.
- **Bounding the number of calls.** A service that retries a failed call to a dependency without limit
  passes an effect line for the call, since a call and its retries after failed attempts are one effect
  ([ADR 0040](adr/0040-make-the-dsl-s-syntax-consistent.md)). Whether a line can bound how many attempts
  it allows.
- **Checking a third-party specification against a sandbox.** A specification of a third-party API
  (ADR 0017) can drift from the provider. Running it against the provider's sandbox or paper-trading
  account would check what the sandbox does, with the cost of network access, credentials and a state
  that cannot be reset between test cases.
- **Weights and asked-for boundary values.** [ADR 0028](adr/0028-generate-structured-and-invalid-input.md)
  settles structured data, fixed sets of values, optional fields, lengths, invalid inputs and a rule over
  every response. Still open: weights on alternatives, and a specification asking for boundary values
  itself rather than the framework favouring them (ADR 0018). Swarm testing was measured and not adopted
  for now (ADR 0018). A specification of a real system's referral journey shows the cost: the journey is
  eight dependent steps (two people register, one signs in and shares a link, the other signs up through it
  and signs in, the signup is delivered, the grant is read). With four other kinds of signup beside the
  one through a link, it was not reached in 400 test cases of up to 40 steps, even with two people instead
  of three; a copy without the other four reached it in test case 130. Splitting an action so that the case
  that matters is an action of its own, and cutting the people, were the only levers. Paying the referral
  adds two more dependent steps (a buy fills, its event is delivered) before the grant is read again: even
  in a copy without the other signups, and without the KYC approvals that pay nothing, that read was not
  reached in 500 test cases of up to 40 steps with one seed, and was reached in test case 248 with another.
  What a run reached ([ADR 0056](adr/0056-report-which-rules-a-run-reached.md)) measures it: in 200 test
  cases of the whole specification, a link was shared in 12, someone signed up through one in 4, against
  149 for a signup without a link, and a referral was recorded in none, so no rule after it was applied.
  Each step needs the one before it (a token to share with, a link to sign up through), and actions with
  no such need are chosen as often. [ADR 0057](adr/0057-build-on-test-cases-that-reached-a-rule-first.md)
  draws only among the actions that can run and builds on test cases that reached a rule first: with the
  same seed, a referral was recorded in 8 test cases and paid in 3, at 20 steps. Over four seeds of 200
  test cases, two recorded and paid referrals and two recorded none; with 500, those two recorded 5 and 16,
  and the second paid 16. How far a run gets depends on how early one test case records a referral, which
  the others then build on. Two of its causes:
  - **A refusal is new too.** With two people, a person who signs up abroad is excluded for good, and a
    signup through their link is refused. That refusal is a rule no test case had applied, so the test case
    is kept and built on, though nothing after it can record a referral: the seeds that recorded none
    applied it in 17 and 18 test cases.
  - **What no rule tells apart is not steered towards.** Reading the grant between its recording and its
    payout was applied with one seed of the six runs, and a payout after the sharer was excluded since with
    the same one: each needs its steps in an order that applies no new rule on the way. `rooms`'
    `double-delivery` is the same case: a viewer's second subscription to their own room applies the rule
    the first did, and seed 0 did not find it in 3000 test cases.

  [ADR 0058](adr/0058-search-the-model-for-a-path-to-each-rule.md) takes the path to each rule from a
  search of the model alone, replayed as the start of a test case: every rule of the referral
  specification is applied within the first few test cases, and a rule the search finds no path to is
  marked. Undecided: whether weights are still needed; whether a pick such as a delivery should favour what
  was made last; and how to reach what no rule tells apart, such as `rooms`' second subscription: counting
  pairs of rules applied one after the other did not help, and building on rarer test cases may, which six
  seeds could not tell (ADR 0058).
- **Exhaustiveness checking.** Whether the checker reports when an action's `when` rules do not cover every
  value its `random` definitions can produce, using types inferred from those definitions (never written by
  the author). Easy for booleans, membership and fixed lists of values, feasible for regular expressions,
  hard for arbitrary conditions. Related: whether `otherwise` becomes optional once explicit cases are
  checked. [ADR 0056](adr/0056-report-which-rules-a-run-reached.md) reports, after a run, how many test
  cases applied each rule.
- **Forms of time on the wire.** [ADR 0020](adr/0020-time-in-the-dsl.md) converts times and durations to
  whole seconds and Unix seconds, which [ADR 0040](adr/0040-make-the-dsl-s-syntax-consistent.md) writes
  `seconds(…)` and `unix_seconds(…)`. Still open: milliseconds, ISO 8601 text, the date format of HTTP
  headers and time zones, each as another function; and reading a value from the wire as a time or
  duration through one, `unix_seconds(any expires)`, when a corpus entry needs it.
- **More control of time.** ADR 0020 starts every test case at a fixed instant and moves time only between
  requests. Open: a start instant chosen by the specification or drawn by the framework (to find date
  bugs); time that passes during a request, such as a request expected to time out; and behaviour that
  happens in the background, without a request, such as a job that deletes expired sessions.
  [ADR 0039](adr/0039-mark-an-action-s-stimulus-with-do.md) proposes `do clock advance <duration>` for a
  time step, with `now` the clock's state, which the framework may also move on its own, as ADR 0037
  allows. When it may (always, only when the specification has a time step, or within a bound it states)
  is decided with the faults of imitated infrastructure.
- **Alternatives in patterns.** Whether a response's or an effect's pattern can allow one of several
  values, such as a `status` field that is `"open"` or `"closed"`. `or` cannot be its spelling: it already
  combines values in a `random` definition and conditions in an expression, which agree and never stand
  in the same place, but a JSON value in a pattern can be a condition, so `{"ok": a or b}` would be either
  the condition or two alternatives. A symbol of its own, `|` as in grammars and TypeScript's unions, is
  the direction discussed for [ADR 0040](adr/0040-make-the-dsl-s-syntax-consistent.md); if it is chosen,
  `random` definitions and arguments may move to it too, leaving `or` to logic.
- **Binding the rest of an object.** Whether a pattern can bind the fields it does not name, as
  JavaScript's `const {id, ...rest} = o` does. `...` already means the rest of the fields: taken from a
  value when one is built, `{...basics, "shipping": "pickup"}`, and anything at all in a pattern,
  `{"id": id, ...}`. In a pattern, `...o` with an existing `o` would expect `o`'s fields, so a bare
  `...rest` would bind or spread depending on whether `rest` is defined, the trap [ADR
  0040](adr/0040-make-the-dsl-s-syntax-consistent.md) avoids by binding names only with `any` and `new`.
  The direction discussed: `...any rest`.
- **Matching text with regular expressions.** Whether `matching /<regex>/`, which draws text in a `random`
  definition, also checks text the service produced. The direction discussed for
  [ADR 0021](adr/0021-effects-in-the-dsl.md): `<text> matching /<regex>/` as a condition, so a value inside
  a JSON body is bound with `any` and tested in `where`, as every condition is (ADR 0015); the same for a
  name bound in a file path; and `text matching /<regex>/` in place of a whole body or a file's contents, as
  in a `random` definition. A match covers the whole text, captures do not bind, and drawing and matching
  share one dialect, which has negated classes since `in` tests text against it
  ([ADR 0028](adr/0028-generate-structured-and-invalid-input.md)). It is what makes part of a text
  (a line in a log) and values with a known shape (tokens, ids) checkable. A corpus bug that only it
  catches is needed, such as a log line written without its newline.
- **Names in the `service` block.** [ADR 0054](adr/0054-name-expressions-with-let.md) names values in the
  model language with `let`. Whether a name can stand in the `service` block too, such as an image digest
  two services share or a secret written in `command` and in a `dependency` block, is open.

  The port names of [ADR 0013](adr/0013-run-configuration.md) (`port api = 8080`, now in
  `platform server`, `to <service>.api` in a request, `"{api}"` in `command`) are the same kind of name,
  and are considered a mistake
  of the same kind that ADR 0021 avoided with endpoints: the number is the service's, but the name is one
  the specification gives a value for its own reading, and belongs in the mechanism that holds named
  values, not in the service's configuration. The framework still needs to know the port, to wait for it
  and to forward requests to it. A record on names in the `service` block should supersede ADR 0013's port declarations
  (and the `{api}` interpolation, which `--no-isolation --free-ports` relies on) rather than add a second
  way. [ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md) argues the
  other way: it moves `port` lines into `platform server`, where a port's name is the name of an entry
  point, as a function URL's is on `lambda`, and actions and other services reach both by that name. This
  question now weighs whether entry point names stay.
- **Effect lines that pair with effects in more than one way.** The framework pairs each effect line with
  one observed effect that it matches, searching for a pairing that accounts for every line and every
  effect ([ADR 0021](adr/0021-effects-in-the-dsl.md)). Two lines that differ only in the names they bind,
  such as `expect file created at "/data/{any a}"` and `"/data/{any b}"`, match two created files either
  way round, and which file is `a` depends on the order of the search. It matters only when later lines
  use `a` and `b` differently, and then the specification does not say which file is which. Undecided:
  whether `pbt check` reports such lines, or a run reports a pairing that is not the only one, or the
  ambiguity is allowed.
- **Values that depend on the state.** The language has no conditional expression, so a value that is
  `null` or an object depending on the state needs a rule for each case, and several such values need a
  rule for each combination: two aliased GraphQL fields that may each be `null` need four
  ([ADR 0033](adr/0033-graphql-in-the-dsl.md)). Whether to add one, and in what form, when a
  specification shows the rules are too many to read.
- **Invariants over the environment.** Conditions on the files the service holds, checked after every
  action, such as "the data directory holds one file for each stored key". ADR 0021 states effects per
  request instead; whether invariants over the environment are also needed is open until a service needs
  them.
- **Allowances for effects.** ADR 0021 is a closed world: every file a request writes must be expected by
  a line of the action. A service that writes logs or caches as a matter of course needs a line in every
  action, unless the specification can allow such effects once for the service (`/var/log/...`). For
  requests the service sends, ADR 0017 proposes declaring a destination as ignored (analytics, logging):
  answered and never checked. Not in a `dependency` block, which declares what plays a dependency and how
  it fails ([ADR 0031](adr/0031-imitated-dependencies-in-the-dsl.md), rejects that); where
  instead is undecided, as is everything for files.
- **CPU time.** [ADR 0030](adr/0030-resources-in-the-dsl.md) bounds the time a request takes and the
  memory a service may hold, not the CPU time it uses, totals over a run, or the number of CPUs it is
  given. Measured on 2026-12-03 (see "How fast the host is"): the CPU time the guest charges to the
  service's cgroup is no more robust than time on the host. On a CI runner with every CPU busy, the guest
  saw the host take its CPUs from it (steal time), yet charged that time to the service as CPU time: the
  same canvas took 27.6 ms of CPU on a quiet runner and 102 ms on a busy one. Whether a guest kernel built
  to leave steal time out of task time would fix this is unmeasured; the guest kernel is Kata Containers'.
  CPU time also depends on the host's speed as much as time does.
- **Thrashing as a memory violation.** Under [ADR 0030](adr/0030-resources-in-the-dsl.md) only a kill
  is a `resource` violation: the page cache the kernel reclaims at the limit does not count. A service
  whose own memory leaves no room for its code thrashes instead, reading its evicted files again, and
  [ADR 0077](adr/0077-report-a-missed-time-bound-while-the-service-thrashes-at-its-memory-limit-as-a-resource-violation.md)
  reports that only when it makes a step miss a time bound. Whether thrashing should be a violation on
  its own, as needing more than the limit, is open; it would need a threshold on the evicted pages read
  again in a step, set from what a correct service at its limit reads (unmeasured) and what a thrashing
  one does (about 9,000 in a test case of `canvases`' `delete-keeps-pixels` on CI on 2026-12-03).
- **Limits that follow the model.** ADR 0030's memory limit is fixed, so a service whose data has no limit
  needs a capacity in its specification. Whether a service that has no capacity needs a limit that grows
  with the model, and how it would be enforced, is open until one does.
- **Bounds on growth.** How time or memory grows with the size of the input (a request that is linear in
  the size of a canvas, not quadratic), rather than a bound at each step (ADR 0030). A fixed bound on
  work that grows with the data must allow for the largest input on the slowest host, and is then too
  loose for small inputs: on CI on 2026-12-02, the correct `canvases` took 50.7 ms against `within 50ms`
  to create a 1596 by 1890 canvas and report it. Developers often state such a limit as a rate ("this
  endpoint is linear in what it works on"). Three kinds of time limit may be needed side by side:
  - a fixed bound, for a latency target or a client's timeout, as most of the corpus's bounds are;
  - a bound that is a function of the model, a fixed part plus a cost per unit of the data (a pixel, an
    item), which still depends on the host's speed;
  - a bound on growth, checked by comparing runs at several sizes on one host, which does not depend on
    the host's speed.

  Growth alone does not catch the corpus's timing bugs: `canvases`' `slow-fill` sets pixels one at a time,
  still linear in them, and its `slow-miss` waits a fixed 250 ms, whatever the data. Open for a bound on
  growth: how many runs a check needs against noise, what its counterexample is (perhaps the smallest pair
  of sizes whose times grow too fast), and how that is shrunk. Open for all: which kinds the language
  states, and how a bound names the data it depends on.

  Growth is what users most often mean by an operation being fast: a key-value store's get does not depend
  on how many keys it holds, while a fill clearly depends on the size of the canvas. Measured on
  2026-12-03, with a get that scans every key planted in `kv-store` and timed at several sizes of its
  store, each in a VM of its own, from outside the guest:
  - A get takes about 0.15 ms on the Mac and 0.5 ms on CI, and its median varies by about 40% from one VM
    to the next, while scanning one key costs about 14 ns. The scan first showed at 30,000
    keys on the Mac, as 2.5 times the correct get, and not at all at 10,000 keys on CI. Filling a store
    costs about 0.5 ms a key, so 14 s for 30,000 keys on the Mac, for each operation checked. Roughly, a
    check needs enough elements that their cost is several times that variation, which for a fast service
    is tens of thousands of elements; filling once and restoring a saved VM, comparing sizes within one VM, or
    repeating more only lower the constant.
  - Counting the instructions a service executes, instead of timing it, would need very little data: it
    does not depend on the host's speed or load. Neither platform offers it. In Virtualization.framework's
    VMs the guest has no performance counters. Hypervisor.framework, with EL2 enabled (macOS 15, M3 or
    later), emulates a PMU for its guest, but with no event counters, and its cycle counter runs at a
    fixed rate of time, so it grows with load as time does. GitHub's runners are a mix: on the AMD ones KVM
    offers guests no PMU at all; on the Intel ones a Firecracker CPU template can show the guest the
    host's counters, but Kata's guest kernel then has no driver for them ("unsupported CPU family 6 model
    173"). Counting from the host, on the VM's threads, needs `perf_event_paranoid` lowered or
    `CAP_PERFMON`, which Debian and Ubuntu do not grant to users by default, and is still Linux only.

  So a check of growth from outside the service is not affordable in every run with what pbt's VMs offer
  today; how growth could be stated and checked otherwise is open.
- **The size of a text.** Whether the model can say how long a text is, for bounds and capacities in terms
  of bytes stored rather than counts.
- **Contents that are not text.** ADR 0021 matches file contents and request bodies as UTF-8 text or JSON.
  Binary contents (images, archives, protocol buffers) match no pattern.
- **Topology.** Where the services, their replicas and the infrastructure between them are declared
  ([ADR 0025](adr/0025-control-the-service-s-infrastructure-within-its-contract.md)):
  in the specification, in a description of the deployment of its own, or imported from files a project
  already has (Compose, Kubernetes manifests), so that it is not stated twice. A deployment described in
  Terraform states cloud resources rather than how they are wired locally, so at most the names of
  queues, topics and tables could be taken from it.
  [ADR 0041](adr/0041-run-several-services-together.md) decides several `service` blocks in one
  specification for services run together, each reaching the others at an address the framework names
  after the block, and [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)
  infrastructure run beside them in `dependency` blocks. Still open: replicas, importing a project's own
  files, and a service with another's address baked in under a name that is not that service's block's.
- **Services that must start in order.** [ADR 0041](adr/0041-run-several-services-together.md) starts
  services run together at once, in no order, and saves them when every port of every one accepts
  connections. A service that calls another while it starts (to load its configuration, or register
  itself) and does not retry fails to start. In VMs, a service cannot reach the others, nor the
  dependencies, until a test case's restore connects them, so such a service never starts there.
  Undecided: whether a service block can say it starts after another, as Compose's `depends_on` does, or
  such a service is expected to wait, and whether VMs are then started and saved in that order.
- **Which service receives a delivery.** When several services run together consume one imitated queue
  ([ADR 0038](adr/0038-imitated-infrastructure-in-the-dsl.md)), which of them receives a message is a
  choice of the infrastructure (ADR 0025). Undecided: whether a `deliver` action names the service, or
  the framework chooses and the action's rules hold whichever service it is.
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
- **How long a message may wait to be delivered.** [ADR 0038](adr/0038-imitated-infrastructure-in-the-dsl.md)
  settles messages as actions and as effects for imitated infrastructure: the framework delivers a message
  when it chooses, any time after it was sent. Undecided: how a specification bounds that, for a contract
  that promises delivery within a time, or a service whose correctness depends on it.
- **Faults of imitated infrastructure.** [ADR 0037](adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md)
  makes a call that fails (before or after it is applied), a batch entry that fails and a call never
  answered choices of an imitation, and [ADR 0038](adr/0038-imitated-infrastructure-in-the-dsl.md) leaves
  them out of its slice, written so that `fulfilment`'s specification does not change when they come.
  Undecided: which faults are drawn, what an unanswered call costs in real time, whether and how a
  specification assumes some away (a service with no timeout on its calls cannot survive a call never
  answered), and where a dependency imitated from its specification
  ([ADR 0031](adr/0031-imitated-dependencies-in-the-dsl.md), which leaves its faults to this
  record) states the error answers its contract allows. `deposits`' `retry-new-key` and
  `analytics-blocking` need it, as `fulfilment`'s `delete-before-send`, `failed-entries-ignored`
  and `skip-seen-messages` need it.
  [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md) decides that the
  same record covers infrastructure run from an image: the framework, which carries every connection to
  it, makes the faults a fault declaration for its protocol allows (DynamoDB's: throttling, an answer
  lost, unprocessed batch items, a short page). `notes`' `unprocessed-ignored` needs it.
  An EventBridge target's own retry policy and dead-letter queue
  ([ADR 0047](adr/0047-imitate-eventbridge-and-route-between-imitations.md)) take effect only when delivery
  to a target fails, and wait for it too.
  The search of the model ([ADR 0058](adr/0058-search-the-model-for-a-path-to-each-rule.md),
  [ADR 0078](adr/0078-check-the-specification-s-model-for-invariants-it-breaks.md)) runs the imitations
  on choices too, so it could draw their faults, and find paths to the rules that only faults reach, such as
  `deposits`' rule for both attempts failing, which has none today. Undecided with the faults: how often the
  search draws them, since sequences that fail often reach the other rules later; how a run injects the
  fault a replayed path drew, at the same step; and what the model does for faults the framework makes on
  the connection to a dependency run from its image, which the model does not hold. Checking invariants
  after faults (`pbt simulate`) is where a specification's handling of failures would be tested.
- **Data owned by other services.** A service often reads, at the start of a test case, data another
  service writes: permissions, accounts, campaigns. The model's `state` starts from a literal, but the
  service's own store can only be filled through its image, a `layer`, or its own requests, which may not
  exist for data it does not own. Undecided: whether a specification states initial records for an
  infrastructure store, and whether they are fixed or drawn.
  [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md) lets an action write
  them into infrastructure run from an image, with a request to it, as another service would; a setup
  program can write fixed ones before the first test case.
- **Rules over the whole run.** Some rules are about the run as a whole, not about one action: a closed
  subscription hears nothing more; a subscription hears only of its own room; a placement delivered after
  its order's cancellation changes nothing; every reserved line of an order is shipped, even when the
  first send failed and the shipment goes out on a redelivery. Today such a rule is spread over several
  actions and the state they keep, and for "hears nothing more" partly over a framework rule (an event
  nobody expected is a violation, [ADR 0034](adr/0034-graphql-subscriptions-in-the-dsl.md)), so a reviewer
  has to rebuild it from several places. In `fulfilment`, a shipment cannot be expected at the action that
  reserved the order, because it may happen at a later delivery; [ADR 0052](adr/0052-expect-what-must-happen-later-with-eventually.md)'s
  `eventually` lines now state it there.

  The direction discussed is to extend `invariant`
  ([ADR 0019](adr/0019-check-invariants-after-every-action.md)) rather than add a construct. Today an
  invariant is a condition that always holds, on the model only. Three extensions are needed, and they
  can be decided separately:
  - **observations**: conditions on what the service did (responses, events, effects, messages sent),
    not only on the model. The file-level `expect` line that every response must meet is already such a
    rule, for responses;
  - **scope**: a rule that holds from some event on ("once a subscription is closed"), so that the history
    is part of the rule. The alternative is to keep history in the model, as `rooms` keeps `listening`,
    which is smaller but leaves the rule's meaning spread over the actions that change that state;
  - **obligations**: something that must follow, within a bound or once the system has settled.
    [ADR 0052](adr/0052-expect-what-must-happen-later-with-eventually.md) decides them in an action, as
    `eventually` lines checked when the test case settles; a deadline on one, and obligations in a rule
    that belongs to no action, are still open.

  Constraints: the forms should stay few. A small fixed set (always, never after, only after, followed by
  within a bound, followed by once settled) covers most rules written in practice (Dwyer, Avrunin and
  Corbett's property specification patterns); nested temporal operators would cost the readability the
  extension is for. A report must name the rule that failed, since it is no longer at the action. Model
  state is still needed to draw values, such as the subscription to close. Related: invariants over the
  environment above. `fulfilment` is the entry that needs this first.
  [ADR 0060](adr/0060-state-rules-over-the-whole-run-in-invariants.md) (proposed) adds observations to
  `invariant`, as `expect` and `expect no` lines on effects and subscription events, scoped by the model,
  and leaves responses in invariants (whose head takes its port from the action's `do` line), triggers,
  scopes with an end, obligations outside an action, deadlines across steps and invariants of imitated
  specifications open.
- **Conditions and values shared across actions.** [ADR 0054](adr/0054-name-expressions-with-let.md)
  names a condition or a value with `let`, without parameters, so a rule that differs by the action's
  arguments is named once in each action: in `rooms` and `projects`, the rule that a room or project the
  viewer does not own looks like one that does not exist; the `Authorization` header of every GraphQL
  action; a condition on each element of a list. ADR 0054 records the direction discussed, functions as
  values that `let` names, written `(viewer, room) { … }`, and leaves it until the corpus shows what is
  still copied. This is about reading, not writing: a name helps the reviewer only where it states a rule
  the inline conditions leave implicit, where the reviewer would otherwise have to check that copies are
  the same, or where copies could drift apart.
- **Expectations on traffic between services.** [ADR 0041](adr/0041-run-several-services-together.md)
  makes the calls between services run together not effects: no line states them, and nothing checks
  them. There are cases for stating some of them:
  - **a time budget for one hop**, a bound on when a call from one service to another is answered, which
    locates the slow service where `within` on the response bounds only the whole request;
  - **that a call happens, or happens once**: a checkout that charges twice with the same idempotency key
    looks correct from outside while payments deduplicates, and is a bug once its window ends;
  - **what a call carries**, such as an authorization or tenant header, or a trace id, passed on to the
    next service, which only the wire shows;
  - **the contract between two services**, which imitating one from its specification
    ([ADR 0017](adr/0017-test-services-that-depend-on-other-services.md)) depends on anyway.

  The difficulty is [ADR 0021](adr/0021-effects-in-the-dsl.md)'s closed world: a rule's effect lines are
  everything it may do, so if lines on traffic between services meant the same, stating one call would
  force a specification to state them all, and so fix how the work is split between services, which
  ADR 0041 rejects. The directions discussed:
  - **Opt-in lines that are open-world.** Traffic between services is unchecked unless a rule states it,
    as an effect line whose destination is a declared port, `to inventory.api`, rather than an address; a
    stated call must happen, and calls no line states are allowed. Simple to add, but a line's meaning
    then depends on its destination: closed-world to an address, open-world to a port.
  - **Make `expect` open-world everywhere**, for traffic between services and for files and calls that
    leave the system alike, and add syntax for stating that nothing else happens, such as
    `expect no network`, or none to one destination or under one path. One meaning for every line, and a
    specification states only what it cares about; but it reverses ADR 0021's default, so a service that
    writes or calls more than it should passes unless the specification says otherwise, and every
    existing specification that relies on the closed world needs such a line.
  - **Make `expect` closed-world for traffic between services too**, and add syntax for allowing traffic
    without stating it, such as allowing any calls from one service to another, or some of them. One
    meaning for every line, and ADR 0021's default kept; but a specification of a system then states, or
    explicitly allows, every pair of services that talk, which is what ADR 0041 set out to avoid, and the
    allowance is close to the open question on allowances for effects.

  None of `shop`'s bugs needs this. A bug that only such a line catches would decide it, such as a
  checkout that asks inventory for the price twice for each order, or one that does not pass on a header
  payments ignores.
- **A step a dependency takes on its own.** [ADR 0031](adr/0031-imitated-dependencies-in-the-dsl.md)
  has a dependency imitated from its specification decide, when it is called, what it will
  later report (a payment that will succeed or fail), and send it when pbt chooses, so every action keeps
  its one `do` line ([ADR 0039](adr/0039-mark-an-action-s-stimulus-with-do.md)). A dependency whose later
  changes depend on time or on each other, such as a broker that fills an order in parts, cannot decide
  them up front. Options: a `do` line naming the dependency itself; a request by another party to the
  dependency's API, as `do sqs send` plays another producer; or a declaration of its own beside `action`.
- **Traffic through infrastructure between services.** [ADR 0041](adr/0041-run-several-services-together.md)
  carries HTTP between the services of a specification without a line for it, but what one service sends
  another through imitated infrastructure is still the specification's to drive: each hop is a `do sqs
  deliver` or `do eventbridge deliver` action with a handle kept in the model, and each put or send a
  service makes is an effect line. A system whose services talk through queues and buses, such as an
  event-driven backend where a signup event reaches one service through an EventBridge rule and an SQS
  queue and that service then calls another, which queues work for itself twice more, needs an action per
  hop and a line per message, and so states how the work is split between services, which ADR 0041
  rejects. [ADR 0052](adr/0052-expect-what-must-happen-later-with-eventually.md)'s `eventually` lets a
  line be met after later steps, but not left out, and its settling delivers only what a dependency
  imitated from its specification owes. Steps discussed, cheapest first:
  - **the boundary from what is declared**: a message a service of the specification sends, and that
    reaches a consumer of the specification (an `event_source`, or a target that names a function or a
    queue with one), is internal. What the specification puts in with a `do` line stays a stimulus, and
    its delivery an action, as today, whatever queue it is in; what a service sends that reaches no
    consumer of the specification leaves the system, and stays an effect line. Nothing new is written; a
    marker of its own would be a third way to say what `event_source` says;
  - **delivery within the step**: pbt delivers to internal consumers as part of the step, which lasts
    until the system is quiet, as for HTTP between services. Redelivery, order, batches and new execution
    environments stay choices, replayed and shrunk, and a report lists the deliveries under the step;
    sends and puts that reach only internal consumers are not effects. A chain becomes one action, with
    its boundary effects and its `afterwards` lines, but nothing interleaves with it;
  - **delivery held past step boundaries**: pbt delivers an internal message at a step boundary it
    chooses, shrinking towards at once, as it sends a dependency's webhooks
    ([ADR 0031](adr/0031-imitated-dependencies-in-the-dsl.md)), and settling delivers what is still held.
    This brings back the interleavings, such as a read before the chain has run;
  - **where held work lands in the model**: a block on the line that caused it, applied when the delivery
    happens, as ADR 0052's block after an `eventually … from` line is; or reads that accept the state
    before or after, as ADR 0031's alternative outcomes `{ … } or { … }`, checked strictly once settled
    ([ADR 0027](adr/0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md)).

  Undecided: which of these, and whether the first two are one record; whether a specification may still
  drive an internal queue's deliveries itself (pbt deciding everything says not); and a delayed message,
  which waits on the service's clock, since settling does not move it, and should be told apart from a
  system that is not quiet. Messages the specification sends itself, as in `fulfilment`, `notices`,
  `referrals` and `loyalty`, keep their deliveries; what changes there is only a message one of their
  services sends to another, such as `loyalty`'s events from orders. A specification of a real system's referral journey across several services is to show how much
  of it is plumbing before a record is written.
- **How infrastructure is played, if the run chooses.** [ADR 0063](adr/0063-run-several-specifications-together.md)
  settles it for a dependency described by a specification: it is imitated unless the run names the
  specification, which then runs live, and [ADR 0064](adr/0064-name-a-dependency-s-specification-instead-of-saying-it-is-imitated.md)
  names it `specification "<file>"` for that reason. A dependency without a specification of its own
  is still played as its block says: `imitate sqs`, `run "<image>"`. Undecided: whether a run can play
  one differently, such as a real queue, LocalStack or real AWS where the block says `imitate`, and how
  the run would say so.

## Protocol adapters

- **Connections the service opens or speaks first on.** [ADR 0034](adr/0034-graphql-subscriptions-in-the-dsl.md)
  covers connections the framework opens as a client and holds across actions, with handles, event lines
  and `close`. Not covered: connections the service opens to a dependency and keeps, and protocols where
  the service speaks first. A dependency that reports through such a connection, such as a broker's stream
  of order updates, needs one ([ADR 0017](adr/0017-test-services-that-depend-on-other-services.md)), and
  so does a session protocol such as FIX. Undecided: which side opens the connection in the
  specification, and how an imitated dependency's events are caused.
- **Loading adapters the framework does not ship.** Built into a custom `pbt` from a crate, a separate
  process speaking a message protocol (as language servers do), or a WebAssembly component. A process
  allows any language and survives an adapter crashing; WebAssembly is sandboxed and deterministic but
  needs more machinery. Dynamic libraries are ruled out by ADR 0026. ADR 0032's interface is data only, so any of
  the others can provide it. Best decided when there is a real user protocol to load.
  [ADR 0037](adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md) decides
  imitations of infrastructure that users write against a public interface, and leaves their loading to
  this question, which makes it more pressing. Decided with it: how the declarations the framework ships
  (`imitate sqs`, and [ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)'s
  `platform lambda`) and those users write are kept from clashing, such as a prefix or a namespace for
  every AWS declaration (`aws.sqs`, `aws.lambda`).
- **A public interface for platforms.** [ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)
  puts `platform <name> { … }` in every `service` block, with two platforms built in and their
  declarations internal: `server`, for a service that listens on ports, and `lambda`. Undecided: an interface users can implement for other platforms, as ADR 0032 gives protocols
  and [ADR 0037](adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md) gives
  imitations. It must cover platforms where the service connects to the platform and asks for work
  (Lambda) and those where the platform connects to a server the service runs, on a port it chooses
  (Cloud Run, Azure Functions' custom handlers): who connects to whom, whether the service has ports, what
  an entry point is, and starting and stopping environments. Whether it is ADR 0037's interface with calls
  for the service's lifecycle, or a kind of component of its own. Best decided with a third platform,
  between the two built in.
- **API gateways in front of services.** Services deployed behind Amazon API Gateway (REST APIs, HTTP APIs)
  get their requests through it, and its bugs are in what it does to them: a REST API's payload format
  (`multiValueHeaders`, `pathParameters`, the stage) against an HTTP API's, which a function URL uses
  ([ADR 0043](adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)); a stage prefix and
  `{proxy+}` parameters in the path; its integration timeout and payload limit; and above all the claims an
  authorizer puts in `requestContext.authorizer`, which the service trusts without checking a token. A
  gateway is an entry point, not something the service calls, so neither
  [ADR 0031](adr/0031-imitated-dependencies-in-the-dsl.md)'s imitated dependencies nor
  [ADR 0045](adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)'s infrastructure run
  from an image fits it well: an emulator's gateway would invoke functions itself, bypassing the
  framework's Lambda platform, and could only issue claims from tokens it validated. The direction
  discussed is the framework playing it, as it plays a function URL, with the authorizer's claims drawn as
  values so that a test reaches the service's authorization without signing tokens (checking the tokens
  is the authorizer's, and the question on identity providers). Undecided: whether one function behind a
  gateway is an entry point resource of `platform lambda` beside `url`; where an API whose routes lead to
  several functions and services is declared, which is neither a service, a platform resource nor a
  dependency (the question on topology), so that an action sends a request to the API and its routes
  decide which service gets it; whether routes and authorizers are stated in the specification or taken
  from the deployment description; and whether running an emulator's gateway configured by an ADR 0045
  setup is kept as a check of fidelity. Best decided with a corpus entry whose bugs need the routing or
  the authorizer's claims.
  [ADR 0048](adr/0048-imitate-api-gateway-in-front-of-lambda-functions.md) (proposed) imitates API Gateway
  in a `dependency` block, with its routes naming the functions they invoke, request lines naming the API,
  and a Cognito authorizer that checks tokens against a user pool of an imitated Cognito, rather than
  claims drawn without a token. It leaves HTTP integrations to services on `server` open.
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
  serve better than spreading them over entries chosen for other reasons. `projects` is the first entry in another runtime: Node, with Apollo Server installed
  from npm by `npm ci` into a `node_modules/` that is not committed; its image will add that directory with
  the source.
- **Services that act on the random values they choose.** Since
  [ADR 0023](adr/0023-draw-one-of-in-the-order-values-entered-the-state.md) a run is reproducible from its
  seed when the service's behaviour does not depend on the random values it chooses. One whose behaviour
  does (a bug that shows only for some tokens) still varies from run to run, unless the guest's random
  number generator is made repeatable.
- **Half-closed connections on Firecracker.** Firecracker closes a vsock connection in both directions when
  the host closes its writing half, so a client that half-closes and then waits for the reply gets nothing
  ([ADR 0007](adr/0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md)'s Firecracker spike).
  The framework's own HTTP clients do not half-close. Connections relayed between services (ADR 0041) pass a
  half-close on, so a service whose client half-closes would fail on Linux only. Options include framing the
  forwarded streams so that the agent learns of the close in-band, a second channel for the close, or
  declaring half-close unsupported.
- **Stopping the search of the model once it stops finding rules.**
  [ADR 0078](adr/0078-check-the-specification-s-model-for-invariants-it-breaks.md) draws up to 20,000
  sequences and stops once every rule has a path, so a specification with a rule the model never reaches
  takes all 20,000: up to 14 seconds when measured. Undecided: stopping once a number of sequences in a row
  find no new rule. On the corpus, no rule came after more than 277 such sequences; on a referral
  specification of a real system, its main payout rule came after 1,425, so the number needs data from
  more specifications of real systems.
- **Checking a specification against itself.** A run checks a service against its specification; nothing
  checks that the specification would notice a service that is wrong.
  [ADR 0078](adr/0078-check-the-specification-s-model-for-invariants-it-breaks.md) checks, with
  `pbt simulate`, that the model keeps its own invariants. Two further checks are undecided:
  - **Mutating answers**: imitate a service from its specification, answering outside it now and then,
    and expect a failure. An answer the step's own `expect` line rejects is rejected by construction, so this
    says nothing. It says something only when the answer meets the step's `expect` line but differs from
    what the model goes on to believe, so that a later step must notice: a write that answers success and
    changes nothing. That is a change to the imitation's model rather than to its answers, which makes it
    the next item.
  - **Mutating the specification**: change one thing in a copy of the specification (drop an `afterwards`
    line, swap two rules, turn a `==` into `!=`), imitate the service from the copy and test it against the
    original. A mutant that passes shows a behaviour the specification does not observe, such as state no
    action reads back. Undecided: which mutations, how to tell a mutant the specification cannot see from
    one that changes nothing observable (equivalent mutants), whether it runs in the model alone or against
    an imitation over the network, and how the surviving mutants are reported.

## Reporting

- **Failure output.** How minimized failures, observed effects and resource measurements are shown, and
  whether there are machine-readable formats for CI.
- **Logs of the services.** With several services and dependencies in a test case, a failure is hard to
  explain from requests and responses alone. Whether the report includes each service's output for the
  shrunk case, and how it is attributed to steps. In a specification of a real system, a function that
  could not reach its tables was reported only as a message it did not delete; whatever it logged, the
  report did not show, and the cause had to be found by reading its code.
- **Requiring a rule to be reached.** [ADR 0056](adr/0056-report-which-rules-a-run-reached.md) reports
  how many test cases applied each rule, and leaves a run's result alone. Undecided: whether a
  specification can say that a rule must be reached, failing the run otherwise, as a mark on the rule or a
  flag to `pbt run`; a flag that fails on every rule never applied is too blunt where some rules are meant
  to be rare.
- **Stepping through a test case.** [ADR 0046](adr/0046-draw-the-system-a-specification-describes-as-an-interactive-page.md)
  draws the system a specification describes. The same page could play back a test case, usually a shrunk
  failure, step by step, showing at each step what every service and imitation received, answered and
  held: requests and responses, messages sent, delivered and still queued, the model's state, calls
  between services in VMs, and effects matched or missing. Undecided: what a run records for this and in
  what form (all of it for the shrunk case only, or enough to replay it, which joins determinism and
  replay above), whether state is captured after every step or reconstructed by replaying, and how
  steps that run concurrently, such as events heard while later actions run
  ([ADR 0036](adr/0036-check-events-after-their-action-while-later-actions-run.md)), are shown in order.

## Distribution

- **Shipping the VM driver and the guest.** How `pbt run` gets the VM driver (signed on macOS) and the
  guest kernel and initrd on a machine that does not build the project: bundled into the binary, installed
  next to it, or downloaded on first use. [ADR 0014](adr/0014-command-line-interface.md) finds them in the
  development locations, or through `PBT_VMM` and `PBT_GUEST`, until this is decided.
