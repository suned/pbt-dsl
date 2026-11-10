//! A function behind an imitated API Gateway REST API (ADR 0048), run as a host process: the gateway
//! invokes it through its platform with payload format 1.0, answers a mock route itself and a path no route
//! takes with `403`, and reads its response as API Gateway does, so that a refusal without a `statusCode`
//! is the `502` it is on AWS.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/gateway")
}

fn run(variant: &str) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir().join("gateway.pbt")).expect("gateway.pbt");
    let spec = Spec::parse_in("gateway.pbt", &src, &dir()).expect("a correct specification");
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
        max_cases: 30,
        ..Config::default()
    };
    stateful::check(&spec, factory, &config, 6)
}

#[test]
fn correct() {
    match run("correct").result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

#[test]
fn status_left_out() {
    let report = run("status-left-out");
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "{f:#?}");
    assert_eq!(f.violation.check, "send_invalid", "{f:#?}");
    assert!(f.violation.observed.starts_with("status 502"), "{f:#?}");
    let steps: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
    assert_eq!(steps, ["send_invalid"]);
}
