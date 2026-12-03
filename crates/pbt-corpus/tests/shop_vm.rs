//! Acceptance test for `corpus/shop` with each of its three services in a microVM of its own (ADR 0007,
//! 0041), set up from the specification's `service` blocks as `pbt run` does: each service is started and
//! saved once, every test case restores all three, and the host passes the connections between them.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, SHOP};
use pbt_corpus::shape::Size;

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&SHOP, Mode::Vm, "correct", 2, 50);
}

// Each bug lives in a different service: checkout, inventory and payments.
#[test]
#[ignore]
fn stale_price() {
    common::assert_caught(&SHOP, Mode::Vm, "stale-price", 2000);
}

// Not shrunk to its minimal case, as in `shop.rs`.
#[test]
#[ignore]
fn oversell() {
    common::assert_caught_within(
        &SHOP,
        Mode::Vm,
        "oversell",
        500,
        Size {
            steps: 4,
            elements: 0,
            chars: 6,
            magnitude: 8,
        },
        common::THRESHOLD,
    );
}

#[test]
#[ignore]
fn exact_balance_declined() {
    common::assert_caught(&SHOP, Mode::Vm, "exact-balance-declined", 500);
}
