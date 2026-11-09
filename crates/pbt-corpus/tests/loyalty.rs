//! Acceptance test for `corpus/loyalty` that needs no VM. The specification uses time (ADR 0020), for
//! Lambda's retries and an award's expiry, so its services cannot run as plain processes: the planted bugs
//! are caught by `loyalty_vm`.

use pbt::{RunOptions, SetupError};
use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_dsl::Spec;

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("loyalty"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "award-per-delivery",
            "correct",
            "count-not-set",
            "error-swallowed",
            "expiry-from-now",
            "parcels-over-ten",
            "refund-before-award",
        ]
    );
}

#[test]
fn time_needs_isolation() {
    let dir = entry_dir("loyalty");
    let spec = Spec::load(&dir.join("loyalty.pbt")).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        ..RunOptions::default()
    };
    match pbt::sut_factory(&spec, &dir, &options) {
        Err(SetupError::Spec(e)) => assert!(e.contains("uses time"), "{e}"),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("a specification that uses time ran without isolation"),
    }
}
