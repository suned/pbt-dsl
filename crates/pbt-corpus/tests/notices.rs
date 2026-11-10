//! `corpus/notices` (ADR 0004, 0048, 0049) is specified with Cognito at AWS's own `https://` address, which
//! needs VMs, so without isolation only its manifest is checked; `notices_vm` catches its bugs.

use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("notices"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "ack-in-response",
            "alg-from-header",
            "any-client",
            "claim-types",
            "correct",
            "issuer-prefix",
            "signature-unchecked",
            "stale-stops-fanout",
            "status-left-out",
        ]
    );
}
