# 0045. Run infrastructure from its own image beside the services

- **Status:** Accepted
- **Date:** 2026-11-08
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0010](0010-package-suts-as-oci-images.md),
  [0013](0013-run-configuration.md), [0017](0017-test-services-that-depend-on-other-services.md),
  [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md), [0041](0041-run-several-services-together.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0044](0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer), [DSL](../open-questions.md#dsl)

## Context

Most services need infrastructure that the framework has no reason to imitate. A service keeps its data in
a DynamoDB table. The bugs worth finding are in how it uses the table, and real implementations of DynamoDB
run locally: DynamoDB Local, AWS's own, or an emulator of many AWS services in one image, such as
LocalStack or floci. floci runs DynamoDB, S3, SNS, Cognito and others from one image of about 90 MB that
starts in milliseconds, and documents native binaries for macOS, which its releases do not carry yet.

[ADR 0025](0025-control-the-service-s-infrastructure-within-its-contract.md) (proposed) names three ways to
control a piece of infrastructure, and this is its third: **the framework runs the real infrastructure and
controls it from outside**. ADR 0025 chose it for DynamoDB first ("DynamoDB Local run with the service"),
since imitating DynamoDB's API is large. [ADR 0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md)
keeps running an emulator as the check of an imitation. [ADR 0041](0041-run-several-services-together.md)
runs several services, each from its own image in a VM of its own, and leaves "infrastructure run beside
the services" out of scope.

A specification can already put DynamoDB Local in a `service` block of its own, and
[`corpus/referrals`](../../corpus/referrals/SPEC.md) stands in for its table with a plain service, `store`,
for want of anything better. That does not work for real infrastructure:

- **It is not the system under test.** A `service` block is part of the system the specification describes:
  the corpus appends `--variant` to its command, a resource violation names it, and nothing distinguishes
  it from the team's own code in a report.
- **Services need it while they start.** ADR 0041 starts services together in no order, and in a VM a
  service cannot reach the others until a test case's restore connects them. A service that reads its
  table's description at start, as many do, never starts.
- **It starts empty.** The service expects its tables to exist, which the open question on creating the
  infrastructure's resources keeps. Their names may be generated, as Terraform's `name_prefix` and
  `random_id` do, and the service is configured with what was generated.
- **Other parts of the system write to it too.** A table is often shared: another service, or a migration
  from an older one, writes items that this service reads (the open question on data owned by other
  services).

What it does not need is most of what an imitation gives. A table the service owns is internal state, as
the service's memory is, and the specification sees it through the service's interface (ADR 0003): a rule
that read the table would tie the specification to its layout. The service's calls to it are how the
service is built, as calls between services are (ADR 0041), not effects. A team that runs DynamoDB Local in
Compose wants the same here, with the framework's clock, reset between test cases and shrinking around it.

[`corpus/notes`](../../corpus/notes/SPEC.md) is the worked example: a service in Node with the AWS SDK v3
that keeps each user's notes in a DynamoDB table, run against DynamoDB Local. Each of its bugs passes a unit test
that stands in for the table with a dictionary, and shows only against what DynamoDB does.

A specification must be able to say:

1. **what runs**, from which image, configured how, and where the services reach it;
2. **how its resources are created**, once, with the tools a team already has (the AWS CLI, Terraform, a
   script), before the services start;
3. **the values that creation produced**, such as a generated table name, for the services' configuration
   and for the specification;
4. **requests to it**, for what other parts of the system do with it.

## Options considered

1. **Where it is declared.**
   - (a) A `service` block, as today, with a mark that it is not under test. A second kind of service, and
     every rule about services needs an exception for it.
   - (b) A block of its own, `container aws { … }` or `infrastructure aws { … }`. ADR 0038 rejected the same
     for imitations (its option 1a): a second kind of block for something the service depends on.
   - (c) **ADR 0031's and ADR 0038's `dependency` block, with `run` in place of `imitate`.** A dependency is
     what the system uses; what plays it is the line at its head: `imitate sqs` (ADR 0037),
     `imitate "payments.pbt"` (ADR 0031, proposed), and now `run "<image>"`, the real thing. ADR 0025's
     three ways become the three heads of one block.
2. **What runs, and where it is reached.**
   - (a) **`run "<image>" at "<host>:<port>"`**, mirroring `imitate <imitation> at "<host>:<port>"`. The
     rest of the block takes the entries of a `service` block that say what runs: `layer`, `workdir`,
     `command`, `env`, `ready_timeout` and `memory_limit` (ADR 0013, ADR 0030). The address's host is
     answered with the dependency's VM, so a name baked into a service, `localstack:4566`, works when they
     agree.
   - (b) A `platform server { port … }` block, as a service has. It runs as a server, but a platform is how
     the system's own code is deployed (ADR 0043), and a dependency is reached at one address, as `{sqs}`
     is.
3. **How its resources are created.**
   - (a) By the image itself: LocalStack's init hooks, scripts added with `layer`. Free where an image has
     hooks, but not every image does (DynamoDB Local has none), and nothing tells the framework when
     creation is done.
   - (b) By the service at start. Some services do; most expect their deployment to have done it.
   - (c) By actions of the specification, run once before the save. Possible with ADR 0040's request
     lines, but AWS's JSON protocol written out by hand for every table is the specification of a
     deployment, not of the system, and a team that has Terraform writes it twice.
   - (d) **A `setup` block: a program run once**, as Kubernetes' init containers and Compose's one-shot
     services are. It reaches every dependency at its address, and runs to completion before any service
     starts. A team uses what it has: the AWS CLI, `terraform apply` with the endpoints overridden, a
     script in the service's own language.
4. **The values creation produced.**
   - (a) Fixed in the setup: give each resource the name it should have. Not possible for generated names
     and ids, which Terraform modules generate and some services (Cognito, API Gateway) always do.
   - (b) The service finds them at start, by listing. Some services can; a service configured from
     Terraform's outputs cannot.
   - (c) **Outputs**: the setup writes a JSON object to a file the framework names, each key declared in
     the block with `output <name>`. `{<dependency>.<output>}` in `command` and `env` stands for its value,
     as `{<service>.<port>}` stands for what the framework knows of a port (ADR 0041), and
     `<dependency>.<output>` reads it in an expression, as `<dependency>.<resource>` reads what an
     imitation holds (ADR 0038). Values are any JSON, not only texts, since Terraform's outputs may be
     lists and maps (several tables, a map of queue names), and `terraform output -json` maps onto the
     file with one `jq`.
5. **Requests to it.**
   - (a) None: the specification sees the infrastructure only through the services. Then items that
     another writer puts in a shared table cannot be part of a test.
   - (b) **Request lines `to <dependency>`**, as `to <service>.<port>`: it has one address, so the
     dependency's name is the entry point. The protocol is the request's (`http` for every AWS API), and
     the response is checked as any response is.
6. **Order and saving.**
   - (a) Saved alone, before the services start, and restored for each test case. But a service may write
     to it while it starts (a table created if missing), so its saved state would not match theirs.
   - (b) **Started first, then set up, then the services start; all are saved together** once every
     service is ready, and restored together. A service reaches its dependencies while it starts.
7. **Where the setup runs.**
   - (a) In a VM of its own, from an image. Isolated: it has no internet and no credentials, so it cannot
     touch a real account, and its tools are pinned by the image's digest. But everything it needs must be
     in the image or a layer. For Terraform that means a mirror of its providers built for Linux, several
     hundred MB for AWS's, since `terraform init` cannot download them; running `init` on the host does
     not help, as it fetches the host's build.
   - (b) On the host, as a service's `command` runs with `--no-isolation`. The team's own Terraform, its
     plugin cache and wrapper scripts (`tflocal`) work as they do every day, and nothing boots. But the
     host has the internet and the developer's credentials (`AWS_PROFILE`, `~/.aws`, SSO sessions): a
     module whose endpoints are not overridden would apply to the real account. Its tools are what is
     installed. And it reaches the dependency at another address than the services do.
   - (c) **Both, told apart by `image`**: a setup with an `image` runs in a VM, one without runs on the
     host, in an environment the framework cleans. One concept, the setup program, as a service is one
     concept whether it runs in a VM or with `--no-isolation`.
8. **Without isolation.** The image is a Linux one, and the framework runs images only in VMs.
   - (a) **Refused**, as a `memory_limit` or `now` is: `pbt run --no-isolation` says the specification
     needs VMs.
   - (b) A host program from a `layer`, as a compiled function's host build is (ADR 0043), with the setup
     run again for every test case, since a process cannot be saved. DynamoDB Local runs on any JVM, but
     most images have no such thing, and a setup taking seconds for every test case makes shrinking slow.
   - (c) A container runtime on the host (Docker), the framework controlling it. A second way of running
     images, with none of the VM's control.

## Decision

Options 1 (c), 2 (a), 3 (d), 4 (c), 5 (b), 6 (b), 7 (c) and 8 (a). A `dependency` block whose head is
`run "<image>" at "<host>:<port>"` runs that image in a VM of its own, as a service runs, with its
resources created by a `setup` program, and saves it with the services. The framework controls what
surrounds it, its clock, its network and its reset, and nothing inside it: it makes no choices within its
contract, reads none of its state, and observes no calls to it.

### `notes` in the proposed syntax

```text
// Notes kept for each user in a DynamoDB table (SPEC.md). The gateway in front of the service names the
// user.
service notes {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}"]
  env AWS_ENDPOINT_URL = "http://{dynamodb}"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  env NOTES_TABLE = "{dynamodb.table}"
  env PAGE_SIZE = "2"

  platform server {
    port api = 8080
  }
}

// DynamoDB, run from DynamoDB Local's image: its own behaviour, nothing the framework chooses. It reports
// to AWS when it starts unless told not to, and a VM has no way out.
dependency dynamodb {
  run "amazon/dynamodb-local@sha256:7c1ce43fddc5d38ce68bbdab7e0ea9df6844a85a3df9b5c905da918c1c276625" at "dynamodb.test:8000"
  command = ["java", "-jar", "DynamoDBLocal.jar", "-inMemory", "-disableTelemetry", "-port", "8000"]
  ready_timeout = 20s

  // Creates the table, with a generated name, with the AWS CLI.
  setup {
    image = "amazon/aws-cli@sha256:f0dcd994da5c36ab09becf4259bba4c45ed4ecfd03d51c701912f4d8425b2d49"
    layer "setup" at "/setup"
    command = ["sh", "/setup/create.sh", "http://{dynamodb}"]

    output table
  }
}

// Every note, by user and id.
state notes = empty map

random users = "ada" or "bob"
random ids = text matching /[a-c]/
random texts = text matching /[a-z ]{0,8}/

action create(user from users, id from ids, text from texts) {
  do http POST "/notes" to notes.api with headers {"X-User": user}, body {"id": id, "text": text}
  when user in notes and id in notes[user] -> expect response with status 409, body {"error": "exists"}
  otherwise                                -> {
    expect response with status 201, body {"id": id, "text": text}
    afterwards notes[user][id] becomes {"id": id, "text": text}
  }
}

// Another service writes a note into the shared table, as it is: the user, the id and the text. DynamoDB
// Local wants a signature, and checks none.
action write_elsewhere(user from users, id from ids, text from texts) {
  do http POST "/" to dynamodb with
    headers {
      "X-Amz-Target": "DynamoDB_20120810.PutItem",
      "Content-Type": "application/x-amz-json-1.0",
      "Authorization": "AWS4-HMAC-SHA256 Credential=test/20300101/eu-west-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0",
    },
    body {
      "TableName": dynamodb.table,
      "Item": {"user": {"S": user}, "id": {"S": id}, "text": {"S": text}},
    }
  expect response with status 200
  afterwards notes[user][id] becomes {"id": id, "text": text}
}

action list(user from users) {
  do http GET "/notes" to notes.api with headers {"X-User": user}
  …   // every note of the user, in order of id
}
```

What is new is the head `run … at …`, the `setup` block with its `output` line, `{dynamodb.table}`,
`dynamodb.table` and `to dynamodb`. The rest is as it is: `notes` is a service on `platform server`, and its rules are ADR 0040's.
The bugs, and what the framework must do to find each:

| Bug | What the framework draws | What fails | Needs |
|---|---|---|---|
| `create-overwrites` | two `create` of one id | the second is `201`, not `409` | DynamoDB's `PutItem`, which replaces without a condition |
| `first-page-only` | three `create`, `list` | two notes, not three | DynamoDB's `Limit` and `LastEvaluatedKey` |
| `limit-before-filter` | two `create` by one user, one by the other, `list` by the other | no notes | a `Scan` filtered by user that stops at a page with fewer items than its `Limit`: DynamoDB counts items before the filter |
| `foreign-item-fails` | `write_elsewhere`, `list` | `500`, not `200` | an item another writer put in the table, without the attribute the service adds to its own |
| `unprocessed-ignored` | (with faults) an `import` of two notes, `list` | one note, not two | a `BatchWriteItem` that leaves an item unprocessed |

None of them is found with a dictionary for the table, which refuses nothing, returns everything, filters
before it limits and holds only what the service put in it. The last waits for the record on faults
(below), as `shop`'s `retry-new-key` does; until then the acceptance tests leave it out.

### Rules

- **`dependency <name> { run "<image>" at "<host>:<port>" … }`** declares a dependency run from an OCI image
  (ADR 0010). Its other entries are those of a `service` block that say what runs: `layer`, `workdir`,
  `command`, `env`, `ready_timeout` and `memory_limit`, with the same meanings and defaults. It has no
  `platform` block. It is ready once its port accepts a connection.
- **`{<dependency>}`** in `command` and `env` stands for its address, `<host>:<port>`, as for an imitation:
  in a VM, the one after `at`, which the framework's name service answers with the dependency's VM.
- **`setup { … }`**, at most one in a run dependency, is a program run once after every run dependency is
  ready, and before any service starts. It has the same entries as the dependency, all optional, and
  `output <name>` lines. A setup that exits with a status other than 0, or does not write every declared
  output, stops the run with its output, as a service that never becomes ready does (ADR 0013): exit 3. A
  setup's work is not part of any test case.
- **A setup with an `image`** runs in a VM of its own, which is discarded once it exits. It reaches every
  dependency at its address, as the services do, and nothing else.
- **A setup without an `image`** runs `command` on the host, with a relative `workdir` relative to the
  specification's directory, as a service's does with `--no-isolation`. `{<dependency>}` is then
  `127.0.0.1` and a host port that the framework passes to the dependency's VM. It runs in an environment
  the framework cleans, so that a mistake cannot reach a real account: the host's `PATH` and `HOME`, the
  block's `env`, no `AWS_*` variable of the host's, fixed credentials that no account accepts
  (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`), and `AWS_CONFIG_FILE` and `AWS_SHARED_CREDENTIALS_FILE`
  set to an empty file. A call that escapes to AWS fails to authenticate rather than creating anything.
- **Outputs.** The setup writes a JSON object to the file named by `PBT_OUTPUTS`, which the framework sets
  (`/pbt/outputs.json` in a VM). `{<dependency>.<output>}` in a service's or another dependency's `command`
  or `env` stands for one, a text as it is and any other value as JSON, and `<dependency>.<output>` in an
  expression is its value. `pbt check` reports an output that is not declared. An output keeps its value
  for the whole run: it is part of the saved state. An output that holds an address the setup reached the
  dependency at, such as a queue URL an emulator builds from the request's `Host`, is the setup's address,
  not the services'; a specification builds such a value from `{<dependency>}` instead.
- **Requests to it.** `do <protocol> … to <dependency>` sends a request to its address, as to a service's
  port, and its `expect response` line is checked as any is. It checks the infrastructure, not the
  services, and a failure is reported as any `response` violation, naming the dependency.
- **Saved with the services.** In a VM, the run dependencies start first, in parallel; then the setup runs;
  then the services start, and may reach the dependencies while they do. Once every service is ready,
  every VM is saved at once, and every test case restores them all. A connection open at the save, such
  as an SDK's idle connection to DynamoDB, is reset by the VM's network when it is next used after a
  restore; clients retry such a connection, as they must when any network drops an idle connection.
- **One clock.** Every VM, a dependency's included, has the test case's clock (ADR 0020, ADR 0041), so
  `do clock advance` moves the clock against which DynamoDB expires items, as it moves the service's.
- **Not part of the system's effects.** Connections from services to a run dependency are not effects, as
  traffic between services is not (ADR 0041), and its files are its own. A connection to a port of it
  other than the one after `at` is refused, and is an effect as any connection no line names.
- **Nothing inside it is a choice.** It behaves as it behaves; a run is reproducible from its seed as far as
  it is deterministic.
- **Without isolation**, a specification with a run dependency is refused, with a message that it needs
  VMs.

### How faults will fit

Every connection between a service and a run dependency passes through the framework, as every connection
between services does (ADR 0041). The record on faults decides which are drawn; this one places them, and
the relay to a run dependency must be able to read the requests it carries for them, not only pass bytes.
Each fault is a choice, shrinking towards none (ADR 0025): a specification never says that a call fails
sometimes, and the framework draws a fault wherever the dependency's contract allows one.

The framework knows nothing of a run dependency's contract unless it is told. What it needs is a **fault
declaration** for the protocol: the faults each operation may meet, as data, as ADR 0037 declares an
imitation's choice points. For DynamoDB over AWS's JSON protocol, the framework would ship one:

| Fault | How the framework makes it |
|---|---|
| A call throttled (`ProvisionedThroughputExceededException`, `ThrottlingException`), or answered `500` | answers it itself, without passing it on |
| A connection reset, or a call never answered | closes the connection, or holds it |
| A call applied and its answer lost | passes it on, and drops the answer |
| A transaction cancelled by a conflict | answers `TransactionCanceledException`, without passing it on |
| `UnprocessedItems` of a `BatchWriteItem`, `UnprocessedKeys` of a `BatchGetItem` | passes on some of the items, and answers the rest as unprocessed |
| A page shorter than `Limit`, with `LastEvaluatedKey`, as DynamoDB ends a page at 1 MB | trims the answer, and sets `LastEvaluatedKey` to the last item it keeps |

Each is something DynamoDB does, so a service that fails under one has a bug. What faults cannot make is a
conditional write that loses a race to a writer nobody sees, or a read that returns an older state: the
framework does not have the older state.

### When to run, and when to imitate

Faults make running cover most of what a service gets wrong about infrastructure it uses as a store. What
is left needs an imitation (ADR 0037):

- **Stale state**: an eventually consistent read, or a secondary index that has not caught up, returning
  what was there before a write. Only something that keeps the history can choose which state to return.
- **Delivery**: what reaches the service without a request, when and how often, such as messages from a
  queue (ADR 0038) and records from a stream. A local queue delivers each message once and in order, and
  every bug of `fulfilment` needs it to do otherwise.
- **Inputs the real thing never produces.** A local identity provider, such as Cognito in floci, issues
  only valid tokens. The bugs of a service that checks tokens are in the tokens it should refuse: a
  signature it does not check, `alg: none`, a key the provider does not have, claims changed after
  signing, a key it fetches for every request. Finding them needs the framework to issue tokens with
  claims, keys and algorithms drawn as values and shrunk, and to serve the provider's keys, which is far
  less than the provider's whole API (the open question on identity providers).

Infrastructure that is none of these, a store the service owns, is run, with faults when they come. An
imitation, where one is written, replaces the head of the same `dependency` block.

### Terraform

A team whose infrastructure is described in Terraform can create a run dependency's resources from the same
modules it deploys with, so that table names, keys, indexes, expiry and streams are what production gets.
Nothing in the framework is particular to Terraform; the setup is a program like any other, best run on the
host:

```text
setup {
  workdir = "../infra/notes"
  command = ["sh", "../../pbt/terraform-setup.sh", "http://{aws}"]

  output table
}
```

where the script, the team's own, writes an `_override.tf` that points the AWS provider's `endpoints` at its
argument, skips the checks of credentials and account, and replaces the backend with a local one in a
directory of its own; then runs `terraform init` and `terraform apply -auto-approve`, with `-target` for
the resources a local AWS can make; and writes `terraform output -json`, through `jq`, to `PBT_OUTPUTS`.
How far this works depends on the module, not on the framework: one that also creates networks,
certificates and DNS, or reads data sources from real accounts (remote state, parameters, existing
networks), must be split or targeted. It costs a run the time of `init` and `apply`, once, since what they
create is in the saved state.

A setup that Terraform's own form is built into, and the specification's other settings (an imitated
queue's, a Lambda function's) taken from or checked against Terraform's plan, are left to the open
question on the deployment description as the source of truth.

### Out of scope

- **Reading its state in a rule**, such as the items in a table, and its calls as effects. That is what an
  imitation is for (ADR 0037); a run dependency is seen only through its answers to requests.
- **Faults**, above, which wait for their record.
- **Running it as a host program**, with `--no-isolation` (option 8 (b)). floci and DynamoDB Local could;
  the setup for every test case is the cost. Left to an open question.
- **Several setups, and an order between them.** One program can set up every dependency, as one
  `terraform apply` does.
- **A run dependency as the check of an imitation** (ADR 0037's conformance check). It would use the same
  block, later.
- **Terraform built in**, above.
- **Identity providers**, above, and **TLS** to a dependency, which the open question on TLS keeps: AWS
  SDKs take an `http://` endpoint.

### The corpus

`corpus/notes` is the first entry with infrastructure run from an image. It runs against DynamoDB Local,
AWS's own, rather than floci, whose releases do not yet carry the native binaries its documentation
describes. Its self-check runs DynamoDB Local's host build, which devbox installs, and the setup's script
against it with the AWS CLI, and confirms that DynamoDB Local shows each of the behaviours SPEC.md relies
on; a proxy between the service and the table stands in for the faults the framework will make. The acceptance tests
run only in VMs (`notes_vm`), as `sessions`' and `attachments'` do. Its `setup/create.sh` creates the table
with the AWS CLI, under a name with a generated suffix, and writes the name to `PBT_OUTPUTS`; it runs in a
VM, from the AWS CLI's image, so that the entry also checks that form.

### Order of work

1. The `dependency … run` block, `setup` in both forms and its outputs, `{<dependency>}`, `{<dependency>.<output>}` and
   `<dependency>.<output>` in `pbt check`, with `docs/language.md`.
2. Run dependencies and the setup in VMs, the order of starting and saving, and resetting connections
   open at the save. `create-overwrites`, `first-page-only` and `limit-before-filter` are found.
3. `to <dependency>` in request lines. `foreign-item-fails` is found.
4. With the record on faults, the relay reads requests to a run dependency, and DynamoDB's fault
   declaration; `unprocessed-ignored` is found.

## Consequences

- A service that uses DynamoDB, or anything else with a local image, can be tested as it is deployed, with
  its own configuration and no change to its code, and a team can create the resources with the tools it
  already has, Terraform included.
- Every piece of infrastructure has the same place in a specification, a `dependency` block, whichever of
  ADR 0025's ways plays it, so moving a dependency from a run image to an imitation, when a bug needs its
  choices, changes the block's head and not its users. What each way allows differs: a rule can read an
  imitation's state, and not a run dependency's.
- A setup on the host is as safe as the environment the framework cleans for it: a module whose endpoints
  are not overridden gets credentials no account accepts, but it can still reach the internet. A setup in
  a VM is safe by construction, and pays for it with images and mirrors.
- With faults, running covers the bugs of a service's use of a store that come from calls failing or
  partly succeeding, and imitating DynamoDB is left to stale reads, which makes it much less pressing
  than ADR 0025 assumed.
- Each test case restores one more VM, and a heavy image (DynamoDB Local's JVM, LocalStack's gigabyte)
  costs memory in every one. floci is cheap.
- What the infrastructure does is not controlled, so a run is reproducible only as far as it is
  deterministic. floci and DynamoDB Local are, for one client at a time. A local copy can also be wrong
  about the real thing, in ways a test passes because of; DynamoDB Local is AWS's own, and closer.
- A rule on a request to a run dependency checks the dependency, which a team accepts when it runs the
  same image in Compose.
- ADR 0041's rule that services cannot reach anything while they start is narrowed: they reach the run
  dependencies, which are started and set up before them. Starting services in order among themselves
  stays open.
- The open question on creating the infrastructure's resources is settled for run
  dependencies (by the setup, and in the saved state), the open question on stateful dependencies is
  settled for infrastructure run beside the services, the open question on topology loses infrastructure
  run beside the services, and the open question on data owned by other services gets a way to write such
  data for a run dependency. ADR 0025's second step, DynamoDB Local, is done this way. The open question
  on faults widens to run dependencies, with fault declarations for their protocols. New open question:
  running a dependency without isolation. The open question on the deployment description as the source
  of truth keeps what is particular to Terraform.
