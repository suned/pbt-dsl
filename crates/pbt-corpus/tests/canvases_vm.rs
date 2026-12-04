//! Acceptance test for `corpus/canvases` with every test case in a microVM (ADR 0007, 0010), where the
//! service runs under its `memory_limit` and its outbound calls are timed (ADR 0030).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{CANVASES, Mode};
use pbt_corpus::shape::Size;

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&CANVASES, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn slow_miss() {
    common::assert_caught(&CANVASES, Mode::Vm, "slow-miss", 300);
}

#[test]
#[ignore]
fn backtracking_name() {
    common::assert_caught_within(
        &CANVASES,
        Mode::Vm,
        "backtracking-name",
        300,
        Size {
            steps: 2,
            chars: 23,
            magnitude: 0,
            elements: 0,
        },
        common::NOISY_TIME,
    );
}

#[test]
#[ignore]
fn slow_fill() {
    common::assert_caught(&CANVASES, Mode::Vm, "slow-fill", 300);
}

#[test]
#[ignore]
fn undo_history() {
    // On a host where the service needs more memory, such as CI's x86-64 runners, the case can stall
    // with an extra canvas that adds up past the limit.
    common::assert_caught_within(
        &CANVASES,
        Mode::Vm,
        "undo-history",
        300,
        Size {
            steps: 4,
            chars: 54,
            magnitude: 5123,
            elements: 0,
        },
        common::THRESHOLD,
    );
}

#[test]
#[ignore]
fn delete_keeps_pixels() {
    common::assert_caught(&CANVASES, Mode::Vm, "delete-keeps-pixels", 300);
}

#[test]
#[ignore]
fn batched_capture() {
    common::assert_caught(&CANVASES, Mode::Vm, "batched-capture", 300);
}

#[test]
#[ignore]
fn fill_copies() {
    common::assert_caught(&CANVASES, Mode::Vm, "fill-copies", 300);
}
