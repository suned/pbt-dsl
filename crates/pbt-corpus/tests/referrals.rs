//! Acceptance test for `corpus/referrals` (ADR 0004, 0043), driven by its specification `referrals.pbt`,
//! with its functions run on the Lambda platform the framework serves and its services as host processes:
//! the correct version raises no violation across many seeds, and every planted bug is caught with the
//! expected kind and shrunk to no larger than its known minimal case. Metrics are printed; run with
//! `--nocapture` to see them.
//!
//! The programs are built into `corpus/referrals/bin/` with `go build` beforehand, as `devbox run test-pbt`
//! does.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use common::{Mode, REFERRALS};
use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("referrals"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "correct",
            "counter-ids",
            "header-case",
            "item-id-receipt",
            "poison-hangs",
            "refusal-deleted",
            "status-inferred",
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&REFERRALS, Mode::Process, "correct", 3, 100);
}

#[test]
fn header_case() {
    common::assert_caught(&REFERRALS, Mode::Process, "header-case", 200);
}

#[test]
fn status_inferred() {
    common::assert_caught(&REFERRALS, Mode::Process, "status-inferred", 200);
}

// It needs two users who referred each other, both accounts open, both orders filled, and a new execution
// environment between the two grants, so it is rare among the cases drawn; with seed 0 it is found after
// some 1300.
#[test]
fn counter_ids() {
    common::assert_caught(&REFERRALS, Mode::Process, "counter-ids", 4000);
}

#[test]
fn item_id_receipt() {
    common::assert_caught(&REFERRALS, Mode::Process, "item-id-receipt", 500);
}

#[test]
fn refusal_deleted() {
    common::assert_caught(&REFERRALS, Mode::Process, "refusal-deleted", 500);
}

#[test]
fn poison_hangs() {
    common::assert_caught(&REFERRALS, Mode::Process, "poison-hangs", 500);
}
