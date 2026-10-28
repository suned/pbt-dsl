//! Acceptance test for `corpus/accounts` with every test case in a microVM (ADR 0007, 0010), set up from
//! the specification's `service` block as `pbt run` does (ADR 0013).
//!
//! macOS only, and ignored by default because it needs the signed VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(target_os = "macos")]

mod common;

use common::{ACCOUNTS, Mode};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&ACCOUNTS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn exact_withdraw() {
    common::assert_caught(&ACCOUNTS, Mode::Vm, "exact-withdraw", 300);
}

#[test]
#[ignore]
fn reused_id() {
    common::assert_caught(&ACCOUNTS, Mode::Vm, "reused-id", 300);
}

#[test]
#[ignore]
fn self_transfer() {
    common::assert_caught(&ACCOUNTS, Mode::Vm, "self-transfer", 300);
}

#[test]
#[ignore]
fn thousands() {
    common::assert_caught(&ACCOUNTS, Mode::Vm, "thousands", 300);
}

#[test]
#[ignore]
fn zero_deposit() {
    common::assert_caught(&ACCOUNTS, Mode::Vm, "zero-deposit", 300);
}
