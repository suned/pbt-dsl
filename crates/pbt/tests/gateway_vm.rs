//! The imitated API Gateway (ADR 0048) in front of functions in VMs: each API is reached at its name under
//! the gateway's host, which the VM's network passes to the imitation, and the functions reach the
//! Management API there. The fixtures are those the tests without isolation use; the WebSocket API is also
//! served at AWS's own `https://` address, over TLS (ADR 0049).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir(fixture: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(fixture)
}

/// Runs `<fixture>/<fixture>.pbt`, changed by `edit`, against `variant`.
fn run(
    fixture: &str,
    edit: impl Fn(String) -> String,
    variant: &str,
    cases: usize,
) -> stateful::Report<pbt_dsl::Call> {
    let dir = dir(fixture);
    let file = format!("{fixture}.pbt");
    let src = edit(std::fs::read_to_string(dir.join(&file)).expect("the specification"));
    let spec = Spec::parse_in(&file, &src, &dir).expect("a correct specification");
    let options = RunOptions {
        cache: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pbt-cache")),
        extra_args: vec!["--variant".into(), variant.into()],
        ..RunOptions::default()
    };
    let (factory, _) =
        pbt::sut_factory(&spec, &dir, &options).unwrap_or_else(|e| panic!("set up: {e:?}"));
    let config = Config {
        seed: 0,
        max_cases: cases,
        ..Config::default()
    };
    stateful::check(&spec, factory, &config, 8)
}

fn as_written(src: String) -> String {
    src
}

/// The gateway at AWS's own address, and the functions reaching the Management API there over TLS.
fn at_aws(src: String) -> String {
    src.replace(
        r#"imitate api_gateway at "execute-api.test:80""#,
        r#"imitate api_gateway at "https://execute-api.eu-west-1.amazonaws.com""#,
    )
    .replace(r#""http://{gateway.ws}""#, r#""https://{gateway.ws}""#)
}

fn passes(report: stateful::Report<pbt_dsl::Call>) {
    match report.result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

fn actions(report: &stateful::Report<pbt_dsl::Call>) -> Vec<&str> {
    report.steps.iter().map(|c| c.action.as_str()).collect()
}

#[test]
#[ignore]
fn rest_api() {
    passes(run("gateway", as_written, "correct", 15));
    let report = run("gateway", as_written, "status-left-out", 30);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert!(f.violation.observed.starts_with("status 502"), "{f:#?}");
    assert_eq!(actions(&report), ["send_invalid"]);
}

#[test]
#[ignore]
fn cognito_authorizer() {
    passes(run("authorizer", as_written, "correct", 15));
    let report = run("authorizer", as_written, "claim-types", 200);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert!(
        ["follow", "follow_over_http"].contains(&f.violation.check.as_str()),
        "{f:#?}"
    );
    assert_eq!(actions(&report)[..2], ["register", "sign_in"], "{f:#?}");
}

#[test]
#[ignore]
fn websocket_api() {
    passes(run("websocket", as_written, "correct", 10));
    let report = run("websocket", as_written, "ack-in-response", 20);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "{f:#?}");
    assert_eq!(actions(&report), ["subscribe"]);
}

#[test]
#[ignore]
fn websocket_api_at_aws_s_address() {
    passes(run("websocket", at_aws, "correct", 10));
    let report = run("websocket", at_aws, "stale-stops-fanout", 60);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.observed, "deleted false", "{f:#?}");
    let mut steps: Vec<(&str, &[&str])> = report
        .steps
        .iter()
        .map(|c| (c.action.as_str(), c.departures.as_slice()))
        .collect();
    steps.retain(|(a, _)| *a != "notice");
    assert_eq!(
        steps,
        [
            ("subscribe", &[][..]),
            ("leave", &["no $disconnect"]),
            ("publish", &[]),
        ],
        "{f:#?}"
    );
}
