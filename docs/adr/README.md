# Architecture decision records

An ADR records one significant decision: its context, the options considered, the choice made, and the
consequences. ADRs are how this project keeps its reasoning available to future contributors and agent
sessions ([ADR 0001](0001-record-architecture-decisions.md)).

## When to write one

Write an ADR when a choice:

- shapes architecture or a component boundary;
- adds a dependency that is hard to remove;
- fixes a format, protocol or public interface (including DSL syntax);
- settles an item in [`../open-questions.md`](../open-questions.md);
- rejects an approach that a future contributor would plausibly try again.

Do not write one for naming, local refactors or anything obvious from reading the code.

## How

1. Run `scripts/new-adr.sh "Short title"` from the repository root. It copies [`template.md`](template.md) to
   the next number and fills in the title and date.
2. Fill in Context, Options considered, Decision and Consequences. Keep it short.
3. Set the status:
   - `Proposed` for a decision awaiting the user's approval, and for any user-facing commitment.
   - `Accepted` once approved.
4. Add a row to the index below in the same change.

## Rules

- File names are `NNNN-kebab-case-title.md`. Numbers are never reused.
- Accepted ADRs are immutable apart from their status line. To change a decision, write a new ADR and set
  the old one's status to `Superseded by [NNNN](NNNN-title.md)`.
- A `Rejected` ADR is kept. It records an approach that was considered and turned down.

## Index

| # | Title | Status |
|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted |
| [0002](0002-implementation-language-rust.md) | Implement the framework in Rust | Accepted |
| [0003](0003-black-box-testing-over-network-protocols.md) | Test the SUT as a black box over network protocols, inside a controlled environment | Accepted |
| [0004](0004-verify-framework-with-planted-bug-corpus.md) | Verify the framework against a corpus of reference services with planted bugs | Accepted |
| [0005](0005-manage-development-dependencies-with-devbox.md) | Manage development dependencies with devbox | Accepted |
| [0006](0006-layout-of-a-reference-corpus-entry.md) | Layout of a reference corpus entry | Accepted; amended by [0041](0041-run-several-services-together.md), [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md) |
| [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md) | Run each SUT in a microVM behind a per-platform VM driver | Proposed |
| [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md) | Write the PBT runtime with choice-sequence shrinking | Accepted |
| [0009](0009-pin-the-rust-toolchain-with-rustup-inside-devbox.md) | Pin the Rust toolchain with rustup inside devbox | Accepted |
| [0010](0010-package-suts-as-oci-images.md) | Package SUTs as OCI images | Accepted |
| [0011](0011-form-of-the-dsl-and-its-model-language.md) | Form of the DSL and its model language | Accepted |
| [0012](0012-syntax-of-the-dsl-version-1.md) | Syntax of the DSL, version 1 | Accepted; amended by [0039](0039-mark-an-action-s-stimulus-with-do.md), [0040](0040-make-the-dsl-s-syntax-consistent.md), [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md), [0054](0054-name-expressions-with-let.md) |
| [0013](0013-run-configuration.md) | Run configuration | Accepted; amended by [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md) |
| [0014](0014-command-line-interface.md) | Command-line interface | Accepted |
| [0015](0015-syntax-of-the-dsl-version-2.md) | Syntax of the DSL, version 2 | Accepted |
| [0016](0016-test-command-line-programs-as-well-as-network-services.md) | Test command-line programs as well as network services | Proposed |
| [0017](0017-test-services-that-depend-on-other-services.md) | Test services that depend on other services | Proposed |
| [0018](0018-favour-boundary-values-when-generating-integers.md) | Favour boundary values when generating integers | Accepted |
| [0019](0019-check-invariants-after-every-action.md) | Check invariants after every action | Accepted; amended by [0040](0040-make-the-dsl-s-syntax-consistent.md) |
| [0020](0020-time-in-the-dsl.md) | Time in the DSL | Accepted; amended by [0039](0039-mark-an-action-s-stimulus-with-do.md), [0040](0040-make-the-dsl-s-syntax-consistent.md) |
| [0021](0021-effects-in-the-dsl.md) | Effects in the DSL | Accepted; amended by [0040](0040-make-the-dsl-s-syntax-consistent.md), [0031](0031-imitated-dependencies-in-the-dsl.md) |
| [0022](0022-pin-test-cases-in-the-specification.md) | Pin test cases in the specification | Proposed |
| [0023](0023-draw-one-of-in-the-order-values-entered-the-state.md) | Draw `one of` in the order values entered the state | Accepted |
| [0024](0024-lower-a-choice-by-binary-search-while-shrinking.md) | Lower a choice by binary search while shrinking | Accepted |
| [0025](0025-control-the-service-s-infrastructure-within-its-contract.md) | Control the service's infrastructure within its contract | Proposed |
| [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md) | Write protocol adapters in Rust as two-way codecs | Accepted |
| [0027](0027-specify-eventual-consistency-as-safety-before-settling-and-convergence-after.md) | Specify eventual consistency as safety before settling and convergence after | Proposed |
| [0028](0028-generate-structured-and-invalid-input.md) | Generate structured and invalid input | Accepted; amended by [0040](0040-make-the-dsl-s-syntax-consistent.md), [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md) |
| [0029](0029-shrink-structured-values-by-zeroing-and-realigning-spans.md) | Shrink structured values by zeroing and realigning spans | Accepted |
| [0030](0030-resources-in-the-dsl.md) | Resources in the DSL | Accepted; amended by [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md) |
| [0031](0031-imitated-dependencies-in-the-dsl.md) | Imitated dependencies in the DSL | Accepted; amended by [0061](0061-imitate-a-service-from-its-real-specification.md), [0062](0062-read-a-delivered-message-and-address-an-imitated-service.md) |
| [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md) | Declare a protocol's request form, fields and settings as data | Accepted; amended by [0039](0039-mark-an-action-s-stimulus-with-do.md), [0040](0040-make-the-dsl-s-syntax-consistent.md) |
| [0033](0033-graphql-in-the-dsl.md) | GraphQL in the DSL | Accepted; amended by [0040](0040-make-the-dsl-s-syntax-consistent.md) |
| [0034](0034-graphql-subscriptions-in-the-dsl.md) | GraphQL subscriptions in the DSL | Accepted; amended by [0036](0036-check-events-after-their-action-while-later-actions-run.md) (superseded by [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md)), [0039](0039-mark-an-action-s-stimulus-with-do.md), [0040](0040-make-the-dsl-s-syntax-consistent.md) |
| [0035](0035-give-a-protocol-s-settings-in-the-service-block-for-a-port.md) | Give a protocol's settings in the service block, for a port | Proposed |
| [0036](0036-check-events-after-their-action-while-later-actions-run.md) | Check events after their action, while later actions run | Superseded by [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md) |
| [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md) | Imitate infrastructure through an interface users can implement | Accepted; amended by [0038](0038-imitated-infrastructure-in-the-dsl.md), [0047](0047-imitate-eventbridge-and-route-between-imitations.md) |
| [0038](0038-imitated-infrastructure-in-the-dsl.md) | Imitated infrastructure in the DSL | Accepted; amended by [0040](0040-make-the-dsl-s-syntax-consistent.md), [0047](0047-imitate-eventbridge-and-route-between-imitations.md), [0055](0055-imitate-sqs-message-attributes.md) |
| [0039](0039-mark-an-action-s-stimulus-with-do.md) | Mark an action's stimulus with `do` | Accepted; amended by [0040](0040-make-the-dsl-s-syntax-consistent.md) |
| [0040](0040-make-the-dsl-s-syntax-consistent.md) | Make the DSL's syntax consistent | Accepted; amended by [0042](0042-write-a-condition-on-a-matched-value-beside-its-any.md), [0031](0031-imitated-dependencies-in-the-dsl.md), [0052](0052-expect-what-must-happen-later-with-eventually.md) |
| [0041](0041-run-several-services-together.md) | Run several services together | Accepted |
| [0042](0042-write-a-condition-on-a-matched-value-beside-its-any.md) | Write a condition on a matched value beside its `any` | Accepted |
| [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md) | Run every service on a platform, and add AWS Lambda | Accepted; amended by [0044](0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md), [0047](0047-imitate-eventbridge-and-route-between-imitations.md) |
| [0044](0044-serve-the-lambda-runtime-api-inside-the-function-s-vm.md) | Serve the Lambda Runtime API inside the function's VM | Accepted |
| [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md) | Run infrastructure from its own image beside the services | Accepted |
| [0046](0046-draw-the-system-a-specification-describes-as-an-interactive-page.md) | Draw the system a specification describes as an interactive page | Proposed |
| [0047](0047-imitate-eventbridge-and-route-between-imitations.md) | Imitate EventBridge, and route between imitations | Accepted |
| [0048](0048-imitate-api-gateway-in-front-of-lambda-functions.md) | Imitate API Gateway in front of Lambda functions | Accepted |
| [0049](0049-imitate-cognito-user-pools-and-serve-imitations-over-tls.md) | Imitate Cognito user pools, and serve imitations over TLS | Accepted |
| [0050](0050-let-a-cognito-client-allow-the-admin-password-flow.md) | Let a Cognito client allow the admin password flow | Accepted |
| [0051](0051-interpolate-strings-the-same-way-everywhere.md) | Interpolate strings the same way everywhere | Accepted |
| [0052](0052-expect-what-must-happen-later-with-eventually.md) | Expect what must happen later with eventually | Accepted |
| [0053](0053-wait-out-every-effect-line-s-bound-before-the-next-step.md) | Wait out every effect line's bound before the next step | Accepted |
| [0054](0054-name-expressions-with-let.md) | Name expressions with `let` | Accepted |
| [0055](0055-imitate-sqs-message-attributes.md) | Imitate SQS message attributes | Accepted |
| [0056](0056-report-which-rules-a-run-reached.md) | Report which rules a run reached | Accepted |
| [0057](0057-build-on-test-cases-that-reached-a-rule-first.md) | Build on test cases that reached a rule first | Accepted |
| [0058](0058-search-the-model-for-a-path-to-each-rule.md) | Search the model for a path to each rule | Accepted |
| [0059](0059-keep-one-model-per-service-and-choose-per-run-how-each-runs.md) | Keep one model per service and choose per run how each runs | Proposed |
| [0060](0060-state-rules-over-the-whole-run-in-invariants.md) | State rules over the whole run in invariants | Proposed |
| [0061](0061-imitate-a-service-from-its-real-specification.md) | Imitate a service from its real specification | Accepted |
| [0062](0062-read-a-delivered-message-and-address-an-imitated-service.md) | Read a delivered message and address an imitated service | Accepted |
| [0063](0063-run-several-specifications-together.md) | Run several specifications together | Accepted |
| [0064](0064-name-a-dependency-s-specification-instead-of-saying-it-is-imitated.md) | Name a dependency's specification instead of saying it is imitated | Accepted |
| [0065](0065-delete-runs-of-commands-and-shifted-picks-while-shrinking.md) | Delete runs of commands and shifted picks while shrinking | Proposed |
| [0066](0066-judge-shrinking-by-an-order-and-a-ratchet-and-measure-it-over-seeds.md) | Judge shrinking by an order and a ratchet, and measure it over seeds | Accepted |
| [0067](0067-answer-a-request-open-at-the-save-once-the-vm-is-restored.md) | Answer a request open at the save once the VM is restored | Accepted |
| [0068](0068-rebuild-a-test-case-without-a-command-while-shrinking.md) | Rebuild a test case without a command while shrinking | Accepted |
| [0069](0069-spend-fewer-runs-guessing-a-shift-after-a-deletion.md) | Spend fewer runs guessing a shift after a deletion | Proposed |
| [0070](0070-draw-a-step-s-boundary-choices-whatever-the-state.md) | Draw a step's boundary choices whatever the state | Proposed |
| [0071](0071-give-a-pass-that-keeps-failing-way-to-the-next.md) | Give a pass that keeps failing way to the next | Proposed |
| [0072](0072-develop-and-test-on-linux-in-a-lima-vm-on-macos.md) | Develop and test on Linux in a Lima VM on macOS | Accepted |
| [0073](0073-run-firecracker-unprivileged-in-namespaces-of-the-vm-driver.md) | Run Firecracker unprivileged in namespaces of the VM driver | Accepted |
| [0074](0074-run-ci-on-github-s-x86-64-linux-runners-a-job-for-each-corpus-entry.md) | Run CI on GitHub's x86_64 Linux runners, a job for each corpus entry | Accepted |
| [0075](0075-load-a-restored-firecracker-vms-memory-before-it-runs.md) | Load a restored Firecracker VM's memory before it runs | Accepted |
| [0076](0076-restore-the-next-test-cases-vms-while-one-runs.md) | Restore the next test cases' VMs while one runs | Accepted |
| [0077](0077-report-a-missed-time-bound-while-the-service-thrashes-at-its-memory-limit-as-a-resource-violation.md) | Report a missed time bound while the service thrashes at its memory limit as a resource violation | Accepted |
| [0078](0078-check-the-specification-s-model-for-invariants-it-breaks.md) | Check the specification's model for invariants it breaks | Accepted |
| [0079](0079-show-each-service-s-output-for-the-shrunk-case-step-by-step.md) | Show each service's output for the shrunk case, step by step | Accepted |
| [0080](0080-install-pbt-with-a-nix-flake.md) | Install pbt with a nix flake | Accepted |
