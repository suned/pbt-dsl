//! Acceptance test for `corpus/deposits` that needs no VM. The specification expects the service's
//! analytics as effects (ADR 0021), so its service cannot run as a plain process: the planted bugs are
//! caught by `deposits_vm`, with the payment provider imitated from `provider.pbt` (ADR 0031).

use pbt::{RunOptions, SetupError};
use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_dsl::Spec;

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("deposits"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "analytics-blocking",
            "correct",
            "declined-as-paid",
            "duplicate-credit",
            "late-processing",
            "ordered-event-ids",
            "retry-new-key",
            "unsigned-accepted",
        ]
    );
}

#[test]
fn effects_need_isolation() {
    let dir = entry_dir("deposits");
    let spec = Spec::load(&dir.join("deposits.pbt")).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        ..RunOptions::default()
    };
    match pbt::sut_factory(&spec, &dir, &options) {
        Err(SetupError::Spec(e)) => assert_eq!(
            e,
            "`deposits` expects effects, which need a VM to observe; run it without --no-isolation"
        ),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("a specification that expects effects ran without isolation"),
    }
}
