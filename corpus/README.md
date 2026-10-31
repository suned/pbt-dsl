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

`deposits` is not yet specified. It is the target for imitating a dependency
([ADR 0017](../docs/adr/0017-test-services-that-depend-on-other-services.md), proposed). Every one of its
bugs passes the happy path, where the payment provider accepts every payment and delivers every event once,
in order and signed. Each shows only when the provider does something else its contract allows: a webhook
delivered twice or late, event ids out of order, a request applied and its answer lost, a decline, a
forged webhook, or analytics that are down. Its self-check stands in for the provider with a local
server that answers each call as the step says.

`projects` is not yet specified. It is the target for GraphQL as a protocol
([ADR 0033](../docs/adr/0033-graphql-in-the-dsl.md), proposed, on
[ADR 0026](../docs/adr/0026-write-protocol-adapters-in-rust-as-two-way-codecs.md) and
[ADR 0032](../docs/adr/0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md)). It is the
first entry that is not Python with its standard library: it runs Apollo Server on Node, as services in
production do, so that the adapter is checked against what a real GraphQL server sends. Its packages are
installed from `package-lock.json` into `node_modules/`, which is not committed, by `npm ci`, which
`devbox run test-corpus` and `devbox run test-pbt` run first. Two of its bugs, `orphan-tasks` and
`assignee-email-leak`, return the same `data` as the correct service and differ only in `errors`.

The [virtualization probe](probe/README.md) is not a service. It is the program that checks the
virtualization layer (ADR 0004), in C and Go.

Two kinds of test use the corpus:

- **The framework's acceptance tests**, in `crates/pbt-corpus/tests/`. For each entry they generate and
  shrink test cases against every variant, and check that the correct version raises no violation and
  that every bug is caught with the expected kind, shrunk to no larger than its known minimal case. The
  entry's specification is the `.pbt` file in its directory, such as `kv-store/kv-store.pbt`
  ([language reference](../docs/language.md)).

  ```sh
  devbox run -- cargo test -p pbt-corpus -- --nocapture   # plain processes; prints the metrics
  devbox run test-vm                                      # every test case in a microVM (macOS)
  ```

  The service is set up by the specification's `service` block, through the same code as `pbt run`
  ([ADR 0013](../docs/adr/0013-run-configuration.md)): in a VM from its OCI image, or as a host process
  with free ports. The tests select a variant by appending `--variant <name>` to the block's `command`.

- **Each entry's self-check** (`test_*.py`), which replays the recorded minimal cases to confirm that
  `expected.json` is right. It checks the corpus, not the framework.

  ```sh
  devbox run test-corpus
  ```
