//! A dependency imitated from its specification whose consumer takes what the service puts (ADR 0061): a
//! users service, run as a host process, puts `UserCreated` on the run's bus; the people service's own rule
//! and queue join the run's, and its consumer, imitated, learns of each user when the test case delivers the
//! event, at a step boundary of its choosing.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/joined")
}

fn run(variant: &str, cases: usize) -> (stateful::Report<pbt_dsl::Call>, Spec) {
    let src = std::fs::read_to_string(dir().join("users.pbt")).expect("users.pbt");
    let spec = Spec::parse_in("users.pbt", &src, &dir()).unwrap_or_else(|e| panic!("{e}"));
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
    let report = stateful::check(&spec, factory, &config, 8);
    (report, spec)
}

/// The imitated consumer learns of the users the service signs up, and the lookups find them once it has.
#[test]
fn the_imitated_consumer_learns_of_what_the_service_puts() {
    let (report, spec) = run("correct", 60);
    if !matches!(report.result, RunResult::Passed { .. }) {
        panic!("{:#?}", report.result);
    }
    let reached = spec.reached();
    let applied = |header: &str, line: usize| {
        let mut lines = reached.lines().skip_while(|l| !l.starts_with(header));
        let applied = lines.nth(line).unwrap_or_else(|| panic!("{reached}"));
        !applied.trim_start().starts_with("0 ")
    };
    assert!(applied("people: create_person", 1), "{reached}");
    assert!(applied("look_up", 1), "{reached}");
}

/// A service that drops the field the imitated consumer reads breaks what it relies on, at the step that
/// put the event.
#[test]
fn a_dropped_field_is_the_services_violation() {
    let (report, _) = run("no-user-id", 60);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Effect, "{f:#?}");
    assert!(
        f.violation
            .observed
            .contains("put during step 1 (`sign_up`)"),
        "{f:#?}"
    );
    let steps: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
    assert_eq!(
        steps,
        ["sign_up", "people: deliver UserCreated (from sign_up#1)"],
        "{f:#?}"
    );
}

/// One queue in AWS is declared the same in every specification that declares it.
#[test]
fn a_queue_declared_unlike_the_imitated_specification_is_a_mistake() {
    let src = std::fs::read_to_string(dir().join("users.pbt"))
        .expect("users.pbt")
        .replace(
            "dependency people {",
            "dependency sqs {\n  imitate sqs at \"sqs.test:80\"\n\n  queue events {\n    name = \"people-events\"\n    visibility_timeout = 10s\n  }\n}\n\ndependency people {",
        );
    let error = Spec::parse_in("users.pbt", &src, &dir()).expect_err("a mistake");
    assert!(
        error.contains("`people.pbt`, which `people` imitates, declares the queue `people-events` unlike this specification's `sqs.events`"),
        "{error}"
    );
}
