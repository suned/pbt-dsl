# Reference corpus

Small reference services with planted bugs. Together they are the framework's acceptance suite
([ADR 0004](../docs/adr/0004-verify-framework-with-planted-bug-corpus.md)). The layout of an entry is
defined in [ADR 0006](../docs/adr/0006-layout-of-a-reference-corpus-entry.md).

| Entry | Exercises | Language |
|---|---|---|
| [`kv-store`](kv-store/SPEC.md) | stateful model, actions | Python (stdlib) |
| [`accounts`](accounts/SPEC.md) | JSON bodies, numbers, ids assigned by the service, actions on two accounts, invariants over the model | Python (stdlib) |
| [`sessions`](sessions/SPEC.md) | time in the model, a clock the framework controls | Python (stdlib) |
| [`attachments`](attachments/SPEC.md) | file effects, outbound connections, a webhook the framework imitates, a file written after the response | Python (stdlib) |
| [`orders`](orders/SPEC.md) | structured and invalid input: nested objects, arrays, optional and conditional fields, fixed sets of values, text outside ASCII | Python (stdlib) |
| [`canvases`](canvases/SPEC.md) | time per request, a fixed memory limit with a capacity in the model, an outbound call made in the background within a time | Python (stdlib) |
| [`deposits`](deposits/SPEC.md) | a third-party dependency imitated from its contract: answers that matter, idempotency, faults, signed webhooks delivered at least once and in any order, a destination that is only allowed | Python (stdlib) |
| [`projects`](projects/SPEC.md) | a GraphQL API: aliases, partial data with errors at a path, errors that leave `data` unchanged, nested fields of a mutation's result, error codes, HTTP status and an `Authorization` header | Node, Apollo Server |
| [`rooms`](rooms/SPEC.md) | GraphQL subscriptions held open across actions: who may subscribe, events caused by other actions, delivery to exactly the right subscriptions, closing and ending | Node, Apollo Server, graphql-ws |
| [`fulfilment`](fulfilment/SPEC.md) | infrastructure the framework imitates: an SQS queue that delivers at least once, in any order and in batches, a FIFO queue that deduplicates, calls and batch entries that fail, visibility timeouts, bodies that are not JSON | Node, AWS SDK v3 |
| [`shop`](shop/SPEC.md) | several of the team's own services run together, each from its own image: checkout calling inventory and payments over HTTP, compensation of a refused order, a price read from another service, idempotency relied on across services, a retry whose first answer was lost between two services | Node and Python (standard libraries) |
| [`referrals`](referrals/SPEC.md) | services packaged as AWS Lambda functions: a function URL, an SQS event source with batches and partial failures, a new execution environment for an invocation, an invocation stopped at its timeout | Go, aws-lambda-go |
| [`notes`](notes/SPEC.md) | infrastructure run from its own image (DynamoDB Local): a table created by a setup program under a generated name, conditional writes, `Limit` and `LastEvaluatedKey`, a `Limit` counted before a filter, items another service wrote, unprocessed batch items | Node, AWS SDK v3 |
| [`loyalty`](loyalty/SPEC.md) | an event bus the framework imitates: rules that route by pattern to a queue, with an input transformer, and to a Lambda function invoked asynchronously; events delivered at least once, out of order and late, retries on the service's clock, a call's limit of ten entries, and events one service puts handed on to the next | Go, AWS SDK for Go v2, aws-lambda-go |
| [`notices`](notices/SPEC.md) | functions behind API Gateway and tokens of a Cognito user pool: a REST API with a Cognito authorizer that passes claims as text and reads a response without a `statusCode` as a failure, a WebSocket API that sends a client only what is posted through the Management API and may leave out `$disconnect`, and tokens a verifier must refuse, forged or another app's | Node, graphql-js |

`sessions` uses time ([ADR 0020](../docs/adr/0020-time-in-the-dsl.md)), so its bugs are caught only with
every test case in a VM (`devbox run test-vm`); with plain processes, only its manifest is checked.

`attachments` expects effects ([ADR 0021](../docs/adr/0021-effects-in-the-dsl.md)): every one of its bugs
answers every request correctly and shows only in the files the service writes or the requests it sends.
Like `sessions`, its bugs are caught only in a VM; with plain processes, only its manifest is checked.
`write-behind` writes its files too late, and is caught by a time bound on its file lines
([ADR 0030](../docs/adr/0030-resources-in-the-dsl.md)).

`canvases` bounds resources (ADR 0030). Every one of its bugs answers every request correctly and shows
only in the time a request takes, the memory the service needs or how soon it reports an event, so a
specification that checks only responses passes them all. It sets a `memory_limit`, so, like `attachments`,
its bugs are caught only in a VM.

`orders` draws structured and invalid request bodies
([ADR 0028](../docs/adr/0028-generate-structured-and-invalid-input.md)). Each of its bugs is reached only by
a body with a particular structure, such as an array at its length limit, a boolean where an integer
belongs, or `null` for an optional field.

`deposits` imitates its payment provider from a specification of its own, `provider.pbt`
([ADR 0031](../docs/adr/0031-imitated-dependencies-in-the-dsl.md)), and states the provider's webhooks as
obligations of the call that caused them ([ADR 0052](../docs/adr/0052-expect-what-must-happen-later-with-eventually.md)).
Every one of its bugs passes the happy path, where the payment provider accepts every payment and delivers
every event once, in order and signed. Each shows only when the provider does something else its contract
allows: a webhook delivered twice or late, event ids out of order, a decline, or a forged webhook; or, for
`retry-new-key` and `analytics-blocking`, a request applied and its answer lost and analytics that are
down, which wait for the record on faults. It expects its analytics as effects, so, like `attachments`,
its bugs are caught only in a VM. Its self-check stands in for the provider with a local server that
answers each call as the step says.

`projects` is specified over GraphQL ([ADR 0033](../docs/adr/0033-graphql-in-the-dsl.md)), checked against
its `schema.graphql` when the specification is loaded. It is the
first entry that is not Python with its standard library: it runs Apollo Server on Node, as services in
production do, so that the adapter is checked against what a real GraphQL server sends. Its packages are
installed from `package-lock.json` into `node_modules/`, which is not committed, by `npm ci`, which
`devbox run test-corpus` and `devbox run test-pbt` run first. Two of its bugs, `orphan-tasks` and
`assignee-email-leak`, return the same `data` as the correct service and differ only in `errors`.

`rooms` subscribes to GraphQL subscriptions over WebSocket
([ADR 0034](../docs/adr/0034-graphql-subscriptions-in-the-dsl.md)). Every one of its bugs answers every query
and mutation correctly, and shows only in a subscription: one that should have been refused, an event
missing, sent twice, sent after closing, or with stale data, or a subscription that never ends. Its
packages are installed as `projects`' are. The framework reads subscriptions itself, so its bugs are
caught with plain processes too.

`fulfilment` uses infrastructure the framework imitates: SQS
([ADR 0025](../docs/adr/0025-control-the-service-s-infrastructure-within-its-contract.md),
[ADR 0037](../docs/adr/0037-imitate-infrastructure-through-an-interface-users-can-implement.md) and
[ADR 0038](../docs/adr/0038-imitated-infrastructure-in-the-dsl.md)). Every one of its bugs passes the happy path, where each message is delivered once, alone and in
order, and every call to SQS succeeds. Each shows only when SQS does something else its contract allows: a
message delivered twice, out of order, in a batch, or again after its visibility timeout; a send, or one
entry of a batch, that fails; a FIFO queue that drops a duplicate; or a body that is not JSON. The service
uses the real AWS SDK for JavaScript v3, and finds SQS and its queues through its environment, so that the imitation is
checked against the requests an SDK sends. Its packages are installed as `projects`' are. Its self-check
stands in for SQS with a local server that speaks the SDK's JSON protocol and answers each call as the
step says. The imitation runs on the host, so its bugs are caught with plain processes too. Three of them,
`delete-before-send`, `failed-entries-ignored` and `skip-seen-messages`, need calls that fail, which wait
for the record on faults; the acceptance tests leave them out.

`shop` runs several services together ([ADR 0041](../docs/adr/0041-run-several-services-together.md)),
specified in `shop.pbt`: checkout, in Node, takes orders
and calls inventory and payments, in Python, over HTTP, each with only its standard library and each in a
directory of its own. Every one of its bugs is invisible from any one service's interface: each shows only
in a service other than the one the request went to (stock still reserved after a refused order, a balance
refunded twice), or lives in a part of a service that only another service calls (a reservation that
oversells, a charge that equals the balance declined). Every service accepts every variant of the entry,
and a bug is a branch in the service it belongs to. One bug, `retry-new-key`, needs the network between
checkout and payments to lose an answer after payments applied the charge, which waits for the record on
faults; the acceptance tests leave it out. Its bugs are caught with plain processes, and with each service
in a VM of its own (`shop_vm`, one bug in each service). Its self-check runs the three services as
processes, with a proxy between checkout and payments that loses that answer when a step says so.

`shop` is also specified one service at a time ([ADR 0031](../docs/adr/0031-imitated-dependencies-in-the-dsl.md)):
`inventory/inventory.pbt` and `payments/payments.pbt` test those services on their own, and
`checkout/checkout.pbt` tests checkout against imitations of the other two made from those specifications.
Each bug is then found by the specification of the service it lives in, and checkout's are `effect`
violations at the line for the call it got wrong, a price it did not ask for or a release it did not send.
The test that runs them is `crates/pbt/tests/shop_imitated.rs`.

`referrals` is specified in `referrals.pbt`. It is the target for running services packaged as AWS
Lambda functions ([ADR 0043](../docs/adr/0043-run-every-service-on-a-platform-and-add-aws-lambda.md)): two functions in
Go with `aws-lambda-go`, `api` behind a function URL and `events` behind an SQS event source, with `store`
and `bank`, two plain HTTP services, standing in for a table and the service that pays rewards. Every one
of its bugs passes a unit test that calls a handler with a hand-written event, one message at a time; each
shows only in something the Lambda platform does: a new execution environment between two invocations,
several messages in one invocation and how a partial failure is reported for them, an invocation stopped
at its timeout, header names in lower case, or a response that is not a function URL response. It is the
first entry whose services are compiled: its self-check builds them with `go build`, which fetches
`aws-lambda-go` on its first run, and plays the Lambda platform itself, with a Runtime API server for each
execution environment. The acceptance tests run `go build` into `bin/` first, as `devbox run test-pbt`
does, and `pbt run --no-isolation` serves the Lambda platform to the functions. Every one of its bugs is
caught. In VMs (`referrals_vm`), its programs run from a copy of the entry built for Linux, since `bin/`
holds the host build; the correct variant and `counter-ids`, which needs a new environment, are tested.

`notes` is specified in `notes.pbt`. It is the target for running infrastructure from its own image
([ADR 0045](../docs/adr/0045-run-infrastructure-from-its-own-image-beside-the-services.md)): its service
keeps each user's notes in a DynamoDB table, run from DynamoDB Local's image, which a setup program,
the AWS CLI in an image of its own, creates under a generated name before the service starts, and which
another service writes to as well. Every one of its bugs passes a unit test that stands in for the table
with a dictionary; each shows only against what DynamoDB does: a `PutItem` that replaces an item, a `Limit`
that ends a page before the last item, a `Limit` counted before a filter, or an item without the
attributes the service writes. One, `unprocessed-ignored`, needs DynamoDB to leave an item of a batch
unprocessed, which a local DynamoDB never does and the framework will make as a fault; it waits for the
record on faults, and the acceptance tests leave it out. A dependency run from an image needs a VM, so its
bugs are caught only in VMs (`notes_vm`). Its self-check runs DynamoDB Local's host build, which devbox
installs, starts it once, and gives each case a table of its own through the entry's `setup/create.sh`, run
with the AWS CLI; a proxy between the service and the table makes the faults. DynamoDB Local binds every
interface, so the check needs a machine that allows it. Its packages are installed as `projects`' are.

`loyalty` is specified in `loyalty.pbt`. It is the target for imitating EventBridge and routing between
imitations ([ADR 0047](../docs/adr/0047-imitate-eventbridge-and-route-between-imitations.md)): `orders`, a
Go service on the AWS SDK for Go v2, puts events on a bus and reads an inbox queue that a rule fills with
the carrier's events; a second rule invokes `loyalty`, a function in Go with `aws-lambda-go`,
asynchronously with large orders delivered or refunded; and `ledger`, a plain HTTP service, holds the
points. Every one of its bugs passes a test in which each event is put once and arrives once, in order, at
once; each shows only in what EventBridge, SQS or Lambda may do beyond that: a call of more than ten entries
refused as a whole, an event delivered twice, events out of order, an invocation that fails and must be
retried, or an event delivered late. Its self-check builds the services with `go build`, plays EventBridge
and SQS on a local server and the Lambda platform as `referrals`' does, and applies the entry's two rules
itself. It uses time, so its bugs are caught in a VM.

`notices` is specified in `notices.pbt`. It is the target for imitating API Gateway and Cognito
([ADR 0048](../docs/adr/0048-imitate-api-gateway-in-front-of-lambda-functions.md),
[ADR 0049](../docs/adr/0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md)): `api`, a
GraphQL function behind a REST API with a Cognito authorizer; `socket`, a function that speaks
`graphql-transport-ws` behind a WebSocket API and checks tokens itself, against the keys it fetches from
the pool's issuer; `publisher`, a function fed by an SQS queue, which posts notices to subscribers through
the Management API; and `store`, a plain HTTP service. Every one of its bugs passes a test that calls a
handler with a hand-written event, or checks a token the test signed; each shows only in what API Gateway
or Cognito does beyond that. Cognito is at AWS's own `https://` address, so its bugs are caught only in VMs
(`notices_vm`). Its self-check, `test_variants.js`, plays API Gateway, Cognito and SQS around the handlers
in one Node process. Its packages are installed as `projects`' are.

The [virtualization probe](probe/README.md) is not a service. It is the program that checks the
virtualization layer (ADR 0004), in C and Go.

Two kinds of test use the corpus:

- **The framework's acceptance tests**, in `crates/pbt-corpus/tests/`. For each entry they generate and
  shrink test cases against every variant, and check that the correct version raises no violation and
  that every bug is caught with the expected kind, shrunk to no larger than its known minimal case, fewest
  steps first. A bug the shrinker is known to stop short for is held to the size it reaches instead, a
  ratchet that only goes down
  ([ADR 0066](../docs/adr/0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md)).
  The entry's specification is the `.pbt` file in its directory, such as `kv-store/kv-store.pbt`
  ([language reference](../docs/language.md)).

  ```sh
  devbox run -- cargo test -p pbt-corpus -- --nocapture   # plain processes; prints the metrics
  devbox run test-vm                                      # every test case in a microVM (macOS)
  devbox run measure-shrinking                            # how each bug shrinks over 10 seeds, not judged
  ```

  The service is set up by the specification's `service` block, through the same code as `pbt run`
  ([ADR 0013](../docs/adr/0013-run-configuration.md)): in a VM from its OCI image, or as a host process
  with free ports. The tests select a variant by appending `--variant <name>` to the block's `command`.

- **Each entry's self-check** (`test_*.py`, or `test_*.js` for `notices`), which replays the recorded minimal cases to confirm that
  `expected.json` is right. It checks the corpus, not the framework.

  ```sh
  devbox run test-corpus
  ```
