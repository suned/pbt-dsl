//! Acceptance test for `corpus/sessions` that needs no VM. The specification uses time (ADR 0020), so its
//! service cannot run as a plain process: the planted bugs are caught by `sessions_vm`.

use pbt::{RunOptions, SetupError};
use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_dsl::Spec;

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("sessions"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "correct",
            "expired-refresh",
            "inclusive-expiry",
            "refresh-from-creation",
            "sliding-get"
        ]
    );
}

#[test]
fn time_needs_isolation() {
    let dir = entry_dir("sessions");
    let spec = Spec::load(&dir.join("sessions.pbt")).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        ..RunOptions::default()
    };
    match pbt::sut_factory(&spec, &dir, &options) {
        Err(SetupError::Spec(e)) => assert_eq!(
            e,
            "`sessions` uses time (`now`), which needs the service's clock; run it without --no-isolation"
        ),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("a specification that uses time ran without isolation"),
    }
}
