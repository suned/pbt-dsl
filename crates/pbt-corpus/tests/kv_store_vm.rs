//! Acceptance test for `corpus/kv-store` with every test case in a microVM (ADR 0007, 0010), set up from
//! the specification's `service` block as `pbt run` does (ADR 0013): the image with the entry's files at
//! `/sut`. Each run boots and starts the service once, then saves the VM; every test case restores it.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{KV_STORE, Mode};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&KV_STORE, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn delete_noop() {
    common::assert_caught(&KV_STORE, Mode::Vm, "delete-noop", 300);
}

#[test]
#[ignore]
fn empty_value_crash() {
    common::assert_caught(&KV_STORE, Mode::Vm, "empty-value-crash", 300);
}

#[test]
#[ignore]
fn size_overcount() {
    common::assert_caught(&KV_STORE, Mode::Vm, "size-overcount", 300);
}

#[test]
#[ignore]
fn stale_overwrite() {
    common::assert_caught(&KV_STORE, Mode::Vm, "stale-overwrite", 300);
}
