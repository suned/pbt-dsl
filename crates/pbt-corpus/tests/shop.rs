//! Acceptance test for `corpus/shop` (ADR 0004), driven by its specification `shop.pbt`, with its three
//! services run together as host processes (ADR 0041): the correct version raises no violation across many
//! seeds, and every planted bug that needs no fault between the services is caught with the expected kind
//! and shrunk to no larger than its known minimal case. Metrics are printed; run with `--nocapture` to see
//! them.
//!
//! `retry-new-key` needs the network between checkout and payments to lose an answer, which waits for the
//! record on faults (ADR 0041); it is listed in the manifest but not tested here.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use common::{Mode, SHOP};
use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("shop"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "charge-unit-price",
            "correct",
            "exact-balance-declined",
            "no-release-on-refusal",
            "oversell",
            "refund-not-idempotent",
            "retry-new-key",
            "stale-price",
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&SHOP, Mode::Process, "correct", 3, 100);
}

#[test]
fn no_release_on_refusal() {
    common::assert_caught(&SHOP, Mode::Process, "no-release-on-refusal", 500);
}

#[test]
fn stale_price() {
    common::assert_caught(&SHOP, Mode::Process, "stale-price", 2000);
}

// Its smallest case fails at the order, which is answered `201` instead of `402`. With seed 0 it is found
// at a later `get_balance` instead, after a balance drawn as the boundary value 10, and shrinking keeps only
// cases that fail the same check (ADR 0008): lowering the balance to 1 moves the failure to the order, so
// the case stops at four steps (see the open question on shrinking a threshold over a sum).
#[test]
fn charge_unit_price() {
    common::assert_caught_unshrunk(&SHOP, Mode::Process, "charge-unit-price", 500);
}

// It needs one unit too few for the second order. With seed 0 it is found with two units in stock, an order
// for one and then one for two; lowering the stock or the second order alone makes the case pass, so both
// would have to move at once (see the open question on shrinking a threshold over a sum).
#[test]
fn oversell() {
    common::assert_caught_unshrunk(&SHOP, Mode::Process, "oversell", 500);
}

// It needs a balance equal to the order's amount. With seed 0 it is found with a price and balance of 2;
// lowering either alone makes the case pass, so both would have to move at once (see the open question on
// shrinking a threshold over a sum).
#[test]
fn exact_balance_declined() {
    common::assert_caught_unshrunk(&SHOP, Mode::Process, "exact-balance-declined", 500);
}

#[test]
fn refund_not_idempotent() {
    common::assert_caught(&SHOP, Mode::Process, "refund-not-idempotent", 2000);
}
