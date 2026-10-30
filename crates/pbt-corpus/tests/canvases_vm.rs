//! Acceptance test for `corpus/canvases` with every test case in a microVM (ADR 0007, 0010), where the
//! service runs under its `memory_limit` and its outbound calls are timed (ADR 0024).
//!
//! macOS only, and ignored by default because it needs the signed VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(target_os = "macos")]

mod common;

use common::{CANVASES, Mode};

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
    common::assert_caught(&CANVASES, Mode::Vm, "backtracking-name", 300);
}

#[test]
#[ignore]
fn slow_fill() {
    common::assert_caught(&CANVASES, Mode::Vm, "slow-fill", 300);
}

#[test]
#[ignore]
fn undo_history() {
    common::assert_caught(&CANVASES, Mode::Vm, "undo-history", 300);
}

/// Caught, but not shrunk to its minimal case: an extra canvas holds the total over the limit while the
/// others are lowered to just above it (docs/open-questions.md, "Shrinking a threshold over a sum").
#[test]
#[ignore]
fn delete_keeps_pixels() {
    common::assert_caught_unshrunk(&CANVASES, Mode::Vm, "delete-keeps-pixels", 300);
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
