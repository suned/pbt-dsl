//! Acceptance test for `corpus/rooms` with every test case in a microVM (ADR 0007, 0010), set up from the
//! specification's `service` block as `pbt run` does (ADR 0013). Subscriptions are held across actions
//! through the VM's network (ADR 0034).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, ROOMS};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&ROOMS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn delete_keeps_open() {
    common::assert_caught(&ROOMS, Mode::Vm, "delete-keeps-open", 500);
}

#[test]
#[ignore]
fn double_delivery() {
    common::assert_caught_with_seed(&ROOMS, Mode::Vm, "double-delivery", 500, 1);
}

#[test]
#[ignore]
fn first_missing() {
    common::assert_caught(&ROOMS, Mode::Vm, "first-missing", 500);
}

#[test]
#[ignore]
fn foreign_subscribe() {
    common::assert_caught(&ROOMS, Mode::Vm, "foreign-subscribe", 300);
}

// It needs a room, a subscription to it, its `close`, then a post to the room, in that order.
#[test]
#[ignore]
fn heard_after_close() {
    common::assert_caught(&ROOMS, Mode::Vm, "heard-after-close", 1500);
}

#[test]
#[ignore]
fn stale_edit() {
    common::assert_caught(&ROOMS, Mode::Vm, "stale-edit", 500);
}
