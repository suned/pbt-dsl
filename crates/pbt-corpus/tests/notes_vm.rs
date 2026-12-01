//! Acceptance test for `corpus/notes`, whose service keeps its notes in DynamoDB run from DynamoDB Local's
//! image (ADR 0045), set up from the specification as `pbt run` does: the dependency starts first, its
//! setup creates the table, the service starts, and all are saved together; every test case restores them.
//! A dependency run from an image needs a VM, so there is no test with plain processes.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, NOTES};
use pbt_corpus::expected::{Manifest, entry_dir};

/// `unprocessed-ignored` needs DynamoDB to leave an item of a batch unprocessed, a fault the framework will
/// make (ADR 0045); a local DynamoDB never does.
#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("notes"));
    let mut variants: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    variants.sort();
    assert_eq!(
        variants,
        [
            "correct",
            "create-overwrites",
            "first-page-only",
            "foreign-item-fails",
            "limit-before-filter",
            "unprocessed-ignored",
        ]
    );
}

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&NOTES, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn create_overwrites() {
    common::assert_caught(&NOTES, Mode::Vm, "create-overwrites", 500);
}

#[test]
#[ignore]
fn first_page_only() {
    common::assert_caught(&NOTES, Mode::Vm, "first-page-only", 500);
}

#[test]
#[ignore]
fn limit_before_filter() {
    common::assert_caught(&NOTES, Mode::Vm, "limit-before-filter", 500);
}

#[test]
#[ignore]
fn foreign_item_fails() {
    common::assert_caught(&NOTES, Mode::Vm, "foreign-item-fails", 500);
}
