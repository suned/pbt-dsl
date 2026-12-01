//! Acceptance test for `corpus/referrals` with each of its functions and services in a microVM of its own
//! (ADR 0041, 0044): the guest agent serves each function's program the Runtime API, so that a VM saved
//! with the program waiting for an invocation is restored initialised, and a new execution environment is
//! the program started again inside its VM. The Go programs run from a copy of the entry built for Linux.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, REFERRALS};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&REFERRALS, Mode::Vm, "correct", 2, 50);
}

// State kept in memory, which only a new execution environment shows.
#[test]
#[ignore]
fn counter_ids() {
    common::assert_caught(&REFERRALS, Mode::Vm, "counter-ids", 4000);
}
