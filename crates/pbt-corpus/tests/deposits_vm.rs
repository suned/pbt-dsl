//! Acceptance test for `corpus/deposits` with every test case in a microVM (ADR 0007, 0010), where the
//! framework observes the service's analytics (ADR 0021), and the payment provider is imitated from
//! `provider.pbt` (ADR 0031), its webhooks sent as it owes them (ADR 0052).
//!
//! `retry-new-key` and `analytics-blocking` need a call that fails, which waits for the record on faults
//! (ADR 0031); they are listed in the manifest but not tested here.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{DEPOSITS, Mode};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&DEPOSITS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn duplicate_credit() {
    common::assert_caught(&DEPOSITS, Mode::Vm, "duplicate-credit", 300);
}

#[test]
#[ignore]
fn late_processing() {
    common::assert_caught(&DEPOSITS, Mode::Vm, "late-processing", 300);
}

#[test]
#[ignore]
fn unsigned_accepted() {
    common::assert_caught(&DEPOSITS, Mode::Vm, "unsigned-accepted", 300);
}

#[test]
#[ignore]
fn declined_as_paid() {
    common::assert_caught(&DEPOSITS, Mode::Vm, "declined-as-paid", 300);
}

#[test]
#[ignore]
fn ordered_event_ids() {
    common::assert_caught(&DEPOSITS, Mode::Vm, "ordered-event-ids", 300);
}
