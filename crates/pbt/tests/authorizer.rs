//! A function behind an imitated API Gateway REST API with a Cognito authorizer, and an HTTP API with a JWT
//! authorizer (ADR 0048, 0049), run as a host process: the gateway asks the imitated user pool to check each token, refuses one the pool would
//! not accept, forged ones included, with `401`, and passes the claims of the others on as text, so that a
//! function that reads `email_verified` as a boolean refuses every user.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/authorizer")
}

fn run(variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir().join("authorizer.pbt")).expect("authorizer.pbt");
    let spec = Spec::parse_in("authorizer.pbt", &src, &dir()).expect("a correct specification");
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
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
    stateful::check(&spec, factory, &config, 8)
}

#[test]
fn correct() {
    match run("correct", 60).result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

#[test]
fn claim_types() {
    let report = run("claim-types", 200);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "{f:#?}");
    assert!(f.violation.observed.starts_with("status 403"), "{f:#?}");
    // Through either API.
    let steps: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
    assert_eq!(steps[..2], ["register", "sign_in"], "{f:#?}");
    assert_eq!(steps.len(), 3, "{f:#?}");
    assert!(
        ["follow", "follow_over_http"].contains(&f.violation.check.as_str()),
        "{f:#?}"
    );
}
