//! Acceptance test for `corpus/canvases` that needs no VM. The specification sets a `memory_limit` (ADR
//! 0024), so its service cannot run as a plain process: the planted bugs are caught by `canvases_vm`.

use pbt::{RunOptions, SetupError};
use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_dsl::Spec;

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("canvases"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "backtracking-name",
            "batched-capture",
            "correct",
            "delete-keeps-pixels",
            "fill-copies",
            "slow-fill",
            "slow-miss",
            "undo-history"
        ]
    );
}

#[test]
fn a_memory_limit_needs_isolation() {
    let dir = entry_dir("canvases");
    let spec = Spec::load(&dir.join("canvases.pbt")).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        ..RunOptions::default()
    };
    match pbt::sut_factory(&spec, &dir, &options) {
        Err(SetupError::Spec(e)) => assert_eq!(
            e,
            "`canvases` sets a `memory_limit`, which needs a VM to enforce; run it without --no-isolation"
        ),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("a specification with a memory limit ran without isolation"),
    }
}
