//! Acceptance test for `corpus/attachments` that needs no VM. The specification expects effects (ADR
//! 0021), so its service cannot run as a plain process: the planted bugs are caught by `attachments_vm`.

use pbt::{RunOptions, SetupError};
use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_dsl::Spec;

/// `write-behind` is listed but not yet tested: it needs a time bound on a file effect (ADR 0024, proposed).
/// Until then the framework reports it as an `effect`, not the `timeout` its manifest records.
#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("attachments"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "correct",
            "delete-keeps-file",
            "missing-notify",
            "newline-on-disk",
            "notify-unchanged",
            "phone-home",
            "read-writes",
            "stray-log",
            "unescaped-key",
            "write-behind",
            "wrong-event"
        ]
    );
}

#[test]
fn effects_need_isolation() {
    let dir = entry_dir("attachments");
    let spec = Spec::load(&dir.join("attachments.pbt")).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        ..RunOptions::default()
    };
    match pbt::sut_factory(&spec, &dir, &options) {
        Err(SetupError::Spec(e)) => assert_eq!(
            e,
            "`attachments` expects effects, which need a VM to observe; run it without --no-isolation"
        ),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("a specification that expects effects ran without isolation"),
    }
}
