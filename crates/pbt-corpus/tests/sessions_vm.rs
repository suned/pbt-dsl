//! Acceptance test for `corpus/sessions` with every test case in a microVM (ADR 0007, 0010), whose clock
//! the framework sets before every request (ADR 0020).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, SESSIONS};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&SESSIONS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn inclusive_expiry() {
    common::assert_caught(&SESSIONS, Mode::Vm, "inclusive-expiry", 300);
}

#[test]
#[ignore]
fn expired_refresh() {
    common::assert_caught(&SESSIONS, Mode::Vm, "expired-refresh", 300);
}

#[test]
#[ignore]
fn refresh_from_creation() {
    common::assert_caught(&SESSIONS, Mode::Vm, "refresh-from-creation", 300);
}

#[test]
#[ignore]
fn sliding_get() {
    common::assert_caught(&SESSIONS, Mode::Vm, "sliding-get", 300);
}
