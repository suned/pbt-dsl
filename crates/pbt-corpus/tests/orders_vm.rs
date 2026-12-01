//! Acceptance test for `corpus/orders` with every test case in a microVM (ADR 0007, 0010), set up from the
//! specification's `service` block as `pbt run` does (ADR 0013).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, ORDERS};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&ORDERS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn bool_quantity() {
    common::assert_caught(&ORDERS, Mode::Vm, "bool-quantity", 300);
}

#[test]
#[ignore]
fn byte_length() {
    common::assert_caught(&ORDERS, Mode::Vm, "byte-length", 300);
}

#[test]
#[ignore]
fn duplicate_sku() {
    common::assert_caught(&ORDERS, Mode::Vm, "duplicate-sku", 300);
}

#[test]
#[ignore]
fn empty_items() {
    common::assert_caught(&ORDERS, Mode::Vm, "empty-items", 300);
}

#[test]
#[ignore]
fn express_address() {
    common::assert_caught(&ORDERS, Mode::Vm, "express-address", 300);
}

#[test]
#[ignore]
fn nested_extra() {
    common::assert_caught(&ORDERS, Mode::Vm, "nested-extra", 300);
}

#[test]
#[ignore]
fn null_note() {
    common::assert_caught(&ORDERS, Mode::Vm, "null-note", 300);
}

#[test]
#[ignore]
fn sorted_items() {
    common::assert_caught(&ORDERS, Mode::Vm, "sorted-items", 300);
}

#[test]
#[ignore]
fn ten_items() {
    common::assert_caught(&ORDERS, Mode::Vm, "ten-items", 300);
}
