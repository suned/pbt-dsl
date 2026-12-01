//! An imitated Cognito user pool (ADR 0049) and a service in a VM that signs users up and in through
//! Cognito's API with the AWS SDK, and checks ID tokens itself, against the keys it fetches from the pool's
//! issuer; both at AWS's own address. The correct service passes, every user it creates expected as an
//! effect, and each check left out is found, with a token the pool issued to another client or one `forge`
//! made, its defect shrunk to the first the service accepts.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cognito")
}

fn run(variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir().join("cognito.pbt")).expect("cognito.pbt");
    let spec = Spec::parse_in("cognito.pbt", &src, &dir()).expect("a correct specification");
    let options = RunOptions {
        cache: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pbt-cache")),
        extra_args: vec!["--variant".into(), variant.into()],
        ..RunOptions::default()
    };
    let (factory, _) =
        pbt::sut_factory(&spec, &dir(), &options).unwrap_or_else(|e| panic!("set up: {e:?}"));
    let config = Config {
        seed: 0,
        max_cases: cases,
        ..Config::default()
    };
    stateful::check(&spec, factory, &config, 10)
}

/// The shrunk steps, each as its action and the departures it shows, such as `forge (forged: alg none)`.
fn steps(report: &stateful::Report<pbt_dsl::Call>) -> Vec<String> {
    report
        .steps
        .iter()
        .map(|c| {
            if c.departures.is_empty() {
                c.action.clone()
            } else {
                format!("{} ({})", c.action, c.departures.join(", "))
            }
        })
        .collect()
}

/// `variant` is caught as a wrong answer to `me`, and shrunk to `minimal`.
fn caught(variant: &str, minimal: &[&str]) {
    let report = run(variant, 300);
    let RunResult::Failed(f) = &report.result else {
        panic!("[{variant}] not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "[{variant}] {f:#?}");
    assert_eq!(f.violation.check, "me", "[{variant}] {f:#?}");
    assert_eq!(steps(&report), minimal, "[{variant}] {f:#?}");
}

#[test]
#[ignore]
fn correct() {
    match run("correct", 100).result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

#[test]
#[ignore]
fn signature_unchecked() {
    caught(
        "signature-unchecked",
        &["register", "log_in", "forge (forged: claim changed)", "me"],
    );
}

#[test]
#[ignore]
fn alg_from_header() {
    caught(
        "alg-from-header",
        &["register", "log_in", "forge (forged: alg none)", "me"],
    );
}

#[test]
#[ignore]
fn issuer_prefix() {
    caught(
        "issuer-prefix",
        &["register", "log_in", "forge (forged: another pool)", "me"],
    );
}

#[test]
#[ignore]
fn any_client() {
    caught("any-client", &["register", "sign_in_elsewhere", "me"]);
}
