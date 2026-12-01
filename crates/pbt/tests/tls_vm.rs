//! An imitation at an `https://` address (ADR 0049): services in VMs reach it at AWS's own name and trust
//! the run's certificate authority without a change, node through `NODE_EXTRA_CA_CERTS` and python through
//! the image's system bundle; a service that does not trust it is reported; and without VMs the
//! specification is refused.
//!
//! The VM tests are ignored by default, because they need the VM driver and the guest image. Run them
//! with `devbox run test-vm`.

use std::path::{Path, PathBuf};

use pbt::{RunOptions, SetupError};
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tls")
}

/// tls.pbt, with `from` replaced by `to`.
fn spec(from: &str, to: &str) -> Spec {
    let src = std::fs::read_to_string(dir().join("tls.pbt")).expect("tls.pbt");
    assert!(src.contains(from), "{from:?} is not in tls.pbt");
    Spec::parse_in("tls.pbt", &src.replacen(from, to, 1), &dir()).expect("a correct specification")
}

fn run(spec: &Spec) -> RunResult {
    let options = RunOptions {
        cache: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pbt-cache")),
        ..RunOptions::default()
    };
    let (factory, _) =
        pbt::sut_factory(spec, &dir(), &options).unwrap_or_else(|e| panic!("set up: {e:?}"));
    let config = Config {
        seed: 0,
        max_cases: 5,
        ..Config::default()
    };
    stateful::check(spec, factory, &config, 4).result
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore]
fn services_trust_an_imitation_at_aws_s_address() {
    match run(&spec("", "")) {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

// A service that names a bundle of its own does not trust the run's authority, and its refused handshake is
// reported rather than taken for a missing answer.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore]
fn a_handshake_the_service_refuses_is_reported() {
    let spec = spec(
        "  command = [\"node\", \"server.js\", \"{api}\"]\n",
        "  command = [\"node\", \"server.js\", \"{api}\"]\n  env NODE_EXTRA_CA_CERTS = \"/etc/hostname\"\n",
    );
    match run(&spec) {
        RunResult::Failed(f) => {
            assert_eq!(f.violation.kind, Kind::Imitation, "{f:#?}");
            assert!(
                f.violation.observed.starts_with("a TLS handshake failed"),
                "{f:#?}"
            );
        }
        other => panic!("not reported: {other:#?}"),
    }
}

#[test]
fn without_vms_it_is_refused() {
    let options = RunOptions {
        no_isolation: true,
        ..RunOptions::default()
    };
    match pbt::sut_factory(&spec("", ""), &dir(), &options) {
        Err(SetupError::Spec(e)) => assert_eq!(
            e,
            "`sqs` is at https://sqs.eu-west-1.amazonaws.com, which needs a VM: without one the name is the real host's, and the trust store the developer's; run it without --no-isolation (ADR 0049)"
        ),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("set up without VMs"),
    }
}
