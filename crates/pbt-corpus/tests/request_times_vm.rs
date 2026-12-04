//! Records how long the requests and effects of the corpus entries with time bounds take in a microVM,
//! for the correct service and each variant whose bug shows only in time, with the CPU time the service
//! used for each (open question "How fast the host is"). Not a test: it asserts nothing about the times.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it with
//! `scripts/measure-request-times.sh`, which sets `PBT_REQUEST_TIMES` and runs the tests one at a time, as
//! the label each records under is the process's. Restoring VMs takes most of a test case's time, so each
//! variant runs a few long test cases rather than many short ones. Budgets can be changed with `PBT_SEEDS`,
//! `PBT_CASES` and `PBT_STEPS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{ATTACHMENTS, CANVASES, Entry, Mode, ROOMS, env_or};

fn record(entry: &Entry, variants: &[&str], cases: usize) {
    let seeds = env_or("PBT_SEEDS", 1);
    let cases = env_or("PBT_CASES", cases);
    let steps = env_or("PBT_STEPS", 200);
    for variant in variants {
        common::record_times(entry, Mode::Vm, variant, seeds, cases, steps);
    }
}

/// Few of a long test case's fills are of a large canvas, where the CPU-bound bug shows, so canvases runs
/// more of them.
#[test]
#[ignore]
fn canvases() {
    record(
        &CANVASES,
        &[
            "correct",
            "slow-miss",
            "backtracking-name",
            "slow-fill",
            "batched-capture",
        ],
        6,
    );
}

#[test]
#[ignore]
fn attachments() {
    record(&ATTACHMENTS, &["correct", "write-behind"], 2);
}

/// Its bugs that time out never deliver at all, so only the correct service is timed.
#[test]
#[ignore]
fn rooms() {
    record(&ROOMS, &["correct"], 2);
}
