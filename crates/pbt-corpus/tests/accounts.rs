//! Acceptance test for `corpus/accounts` (ADR 0004), driven by its specification `accounts.pbt` (ADR 0015),
//! with the SUT as a plain process: the correct version raises no violation across many seeds, and every
//! planted bug is caught with the expected kind and shrunk to no larger than its known minimal case.
//! Metrics are printed; run with `--nocapture` to see them.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use common::{ACCOUNTS, Mode};
use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("accounts"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "correct",
            "exact-withdraw",
            "reused-id",
            "self-transfer",
            "thousands",
            "zero-deposit"
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&ACCOUNTS, Mode::Process, "correct", 5, 100);
}

#[test]
fn exact_withdraw() {
    common::assert_caught(&ACCOUNTS, Mode::Process, "exact-withdraw", 500);
}

#[test]
fn reused_id() {
    common::assert_caught(&ACCOUNTS, Mode::Process, "reused-id", 500);
}

#[test]
fn self_transfer() {
    common::assert_caught(&ACCOUNTS, Mode::Process, "self-transfer", 500);
}

#[test]
fn thousands() {
    common::assert_caught(&ACCOUNTS, Mode::Process, "thousands", 500);
}

#[test]
fn zero_deposit() {
    common::assert_caught(&ACCOUNTS, Mode::Process, "zero-deposit", 500);
}
