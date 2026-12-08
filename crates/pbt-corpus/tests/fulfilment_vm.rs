//! Acceptance test for `corpus/fulfilment` with every test case in a microVM (ADR 0007, 0010), set up from
//! the specification's `service` block as `pbt run` does (ADR 0013). SQS is imitated on the host, and the
//! VM's network passes the service's connections to `sqs.test:80` to it (ADR 0038).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{FULFILMENT, Mode};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&FULFILMENT, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn cancel_before_place() {
    common::assert_caught(&FULFILMENT, Mode::Vm, "cancel-before-place", 500);
}

#[test]
#[ignore]
fn poison_stops_consumer() {
    common::assert_caught(&FULFILMENT, Mode::Vm, "poison-stops-consumer", 500);
}

#[test]
#[ignore]
fn duplicate_reserve() {
    common::assert_caught(&FULFILMENT, Mode::Vm, "duplicate-reserve", 2000);
}

#[test]
#[ignore]
fn first_of_batch() {
    common::assert_caught(&FULFILMENT, Mode::Vm, "first-of-batch", 2000);
}

// With seed 6, as without a VM (fulfilment.rs).
#[test]
#[ignore]
fn content_dedup() {
    common::assert_caught_with_seed(&FULFILMENT, Mode::Vm, "content-dedup", 2000, 6);
}
