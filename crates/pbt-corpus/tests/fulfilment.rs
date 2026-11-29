//! Acceptance test for `corpus/fulfilment` (ADR 0004), driven by its specification `fulfilment.pbt`
//! (ADR 0038), with the SUT as a plain process and SQS imitated by the framework (ADR 0037): the correct
//! version raises no violation across many seeds, and every planted bug that needs only what SQS's contract
//! allows when every call succeeds is caught with the expected kind and shrunk to no larger than its known
//! minimal case. Metrics are printed; run with `--nocapture` to see them.
//!
//! `delete-before-send`, `failed-entries-ignored` and `skip-seen-messages` need calls and batch entries
//! that fail, which wait for the record on faults (ADR 0038); they are listed in the manifest but not
//! tested here.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use common::{FULFILMENT, Mode};
use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("fulfilment"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "cancel-before-place",
            "content-dedup",
            "correct",
            "delete-before-send",
            "duplicate-reserve",
            "failed-entries-ignored",
            "first-of-batch",
            "poison-stops-consumer",
            "skip-seen-messages",
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&FULFILMENT, Mode::Process, "correct", 3, 100);
}

// Its smallest case fails at the order's status read later (`response`), as seed 0 finds it.
#[test]
fn cancel_before_place() {
    common::assert_caught(&FULFILMENT, Mode::Process, "cancel-before-place", 2000);
}

#[test]
fn poison_stops_consumer() {
    common::assert_caught(&FULFILMENT, Mode::Process, "poison-stops-consumer", 500);
}

// It needs stock, a placement, its delivery, its delivery again, then the stock read, in that order. With
// seed 0 it is found by another order placed twice instead, which stops shrinking at a local minimum: one
// step more, a second SKU's stock, that no single deletion or lowering removes (see the open question on
// shrinking a threshold over a sum).
#[test]
fn duplicate_reserve() {
    common::assert_caught_unshrunk(&FULFILMENT, Mode::Process, "duplicate-reserve", 2000);
}

// It needs two placements in one receive, then the second order read.
#[test]
fn first_of_batch() {
    common::assert_caught(&FULFILMENT, Mode::Process, "first-of-batch", 2000);
}

// It needs stock, and two placements with lines alike, both delivered. Found in the third test case, from a
// path the search of the model found (ADR 0058), it stops shrinking at five or six steps where four
// suffice, with the two placements delivered one at a time rather than in one batch.
#[test]
fn content_dedup() {
    common::assert_caught_unshrunk(&FULFILMENT, Mode::Process, "content-dedup", 2000);
}
