//! Acceptance test for `corpus/orders` (ADR 0004), driven by its specification `orders.pbt` (ADR 0028),
//! with the SUT as a plain process: the correct version raises no violation across many seeds, and every
//! planted bug is caught with the expected kind and shrunk to no larger than its known minimal case.
//! Metrics are printed; run with `--nocapture` to see them.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use common::{Mode, ORDERS};
use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("orders"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "bool-quantity",
            "byte-length",
            "correct",
            "duplicate-sku",
            "empty-items",
            "express-address",
            "nested-extra",
            "null-note",
            "sorted-items",
            "ten-items"
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&ORDERS, Mode::Process, "correct", 5, 100);
}

#[test]
fn bool_quantity() {
    common::assert_caught(&ORDERS, Mode::Process, "bool-quantity", 500);
}

#[test]
fn byte_length() {
    common::assert_caught(&ORDERS, Mode::Process, "byte-length", 500);
}

#[test]
fn duplicate_sku() {
    common::assert_caught(&ORDERS, Mode::Process, "duplicate-sku", 500);
}

#[test]
fn empty_items() {
    common::assert_caught(&ORDERS, Mode::Process, "empty-items", 500);
}

#[test]
fn express_address() {
    common::assert_caught(&ORDERS, Mode::Process, "express-address", 500);
}

#[test]
fn nested_extra() {
    common::assert_caught(&ORDERS, Mode::Process, "nested-extra", 500);
}

#[test]
fn null_note() {
    common::assert_caught(&ORDERS, Mode::Process, "null-note", 500);
}

#[test]
fn sorted_items() {
    common::assert_caught(&ORDERS, Mode::Process, "sorted-items", 500);
}

#[test]
fn ten_items() {
    common::assert_caught(&ORDERS, Mode::Process, "ten-items", 500);
}
