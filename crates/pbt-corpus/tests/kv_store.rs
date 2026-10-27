//! Acceptance test for `corpus/kv-store` (ADR 0004), driven by its specification `kv-store.pbt`, with the
//! SUT as a plain process: the correct version raises no violation across many seeds, and every planted
//! bug is caught with the expected kind and shrunk to no larger than its known minimal case. Metrics are
//! printed; run with `--nocapture` to see them.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use std::time::Duration;

use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_runner::{Process, Sut};

/// Starts a fresh SUT as a plain process for every test case.
fn process(manifest: &Manifest, variant: &str) -> Box<dyn FnMut() -> Box<dyn Sut>> {
    let (argv, dir) = (manifest.argv(variant), entry_dir("kv-store"));
    Box::new(move || {
        let process = Process::start(&argv, &dir, Duration::from_secs(10))
            .unwrap_or_else(|e| panic!("start {argv:?}: {e}"));
        Box::new(process) as Box<dyn Sut>
    })
}

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("kv-store"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "correct",
            "delete-noop",
            "empty-value-crash",
            "size-overcount",
            "stale-overwrite"
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&process, "correct", 5, 100);
}

#[test]
fn delete_noop() {
    common::assert_caught(&process, "delete-noop", 500);
}

#[test]
fn empty_value_crash() {
    common::assert_caught(&process, "empty-value-crash", 500);
}

#[test]
fn size_overcount() {
    common::assert_caught(&process, "size-overcount", 500);
}

#[test]
fn stale_overwrite() {
    common::assert_caught(&process, "stale-overwrite", 500);
}
