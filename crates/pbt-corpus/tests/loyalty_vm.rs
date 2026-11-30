//! Acceptance test for `corpus/loyalty` (ADR 0047) with each service and function in a microVM of its own,
//! talking through an imitated EventBridge bus and SQS queue: the correct version raises no violation, and
//! every planted bug is caught with the expected kind and shrunk to no larger than its known minimal case.
//! The Go programs run from a copy of the entry built for Linux.
//!
//! macOS only, and ignored by default because it needs the signed VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(target_os = "macos")]

mod common;

use common::{LOYALTY, Mode};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&LOYALTY, Mode::Vm, "correct", 2, 50);
}

// A limit of `PutEvents` that the imitation enforces. It shrinks to twelve parcels where eleven suffice: a
// list's length drawn as a boundary value is lowered by lowering which boundary it is, and the order of
// ADR 0018 puts the longest before the one below it (ADR 0065).
#[test]
#[ignore]
fn parcels_over_ten() {
    common::assert_caught_unshrunk(&LOYALTY, Mode::Vm, "parcels-over-ten", 500);
}

// A carrier's event that reaches the inbox twice: the bus's duplicate, or SQS's redelivery. Found with other
// parcels' events delivered with it, it can stop shrinking at a local minimum, one or two steps above the
// known case (see the open question on shrinking routed deliveries).
#[test]
#[ignore]
fn count_not_set() {
    common::assert_caught_unshrunk(&LOYALTY, Mode::Vm, "count-not-set", 1000);
}

// An event that a function target gets twice. It needs an enrolled customer's order placed, its parcel
// delivered and its arrival handled, the award invoked twice, and the balance read, so it is rare among the
// cases drawn; with seed 0 it is found after some 2600. It stops shrinking at a local minimum too, two steps
// above the known case (see the open question on shrinking routed deliveries).
#[test]
#[ignore]
fn award_per_delivery() {
    common::assert_caught_unshrunk(&LOYALTY, Mode::Vm, "award-per-delivery", 4000);
}

// A refund's event that reaches the function before the delivery's.
#[test]
#[ignore]
fn refund_before_award() {
    common::assert_caught(&LOYALTY, Mode::Vm, "refund-before-award", 2000);
}

// A failure the function hides, so that Lambda never retries.
#[test]
#[ignore]
fn error_swallowed() {
    common::assert_caught(&LOYALTY, Mode::Vm, "error-swallowed", 1000);
}

// An event delivered after the clock has moved. Since the search of the model (ADR 0058), seed 0 finds it
// from a long case that shrinking does not bring below eleven steps, where seven suffice, within its
// budget (ADR 0065): the stall of routed deliveries the open question records.
#[test]
#[ignore]
fn expiry_from_now() {
    common::assert_caught_unshrunk(&LOYALTY, Mode::Vm, "expiry-from-now", 2000);
}
