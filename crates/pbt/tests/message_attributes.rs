//! SQS message attributes (ADR 0055), with a function fed by an imitated queue run as a host process: the
//! specification sends tasks with a `taskName` attribute, which the function routes on, and states the
//! attributes of what the function sends, a `String` and a `Number`.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/tasks")
}

fn run(variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir().join("tasks.pbt")).expect("tasks.pbt");
    let spec = Spec::parse_in("tasks.pbt", &src, &dir()).expect("a correct specification");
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

/// Routing by the body rather than the attribute fails every greeting, which is then not deleted.
#[test]
fn body_route() {
    let report = run("body-route", 100);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "{f:#?}");
    assert_eq!(f.violation.observed, "deleted false", "{f:#?}");
    let steps: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
    assert_eq!(steps, ["ask_greeting", "greet"], "{f:#?}");
}

/// A `Number` sent as a `String` is text, which the line's integer does not match.
#[test]
fn string_attempt() {
    let report = run("string-attempt", 100);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Effect, "{f:#?}");
    assert!(f.violation.observed.contains(r#""attempt":"1""#), "{f:#?}");
    assert_eq!(report.steps.len(), 2, "{f:#?}");
}
