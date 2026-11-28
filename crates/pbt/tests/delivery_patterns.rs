//! Delivery lines that read what they deliver (ADR 0062), with two functions run as host processes:
//! `users` puts `UserCreated` on an imitated bus, a rule sends it to `people`'s queue, and the
//! specification's consumer takes it by its source and its detail's `userId`, keeping no state of who
//! signed up.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signups")
}

fn source() -> String {
    std::fs::read_to_string(dir().join("signups.pbt")).expect("signups.pbt")
}

fn run_src(src: &str, variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    run_spec(src, variant, cases).0
}

fn run_spec(src: &str, variant: &str, cases: usize) -> (stateful::Report<pbt_dsl::Call>, Spec) {
    let spec = Spec::parse_in("signups.pbt", src, &dir()).expect("a correct specification");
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

/// The consumer takes every person who signs up, by their event's `userId`.
#[test]
fn correct() {
    let (report, spec) = run_spec(&source(), "correct", 60);
    if !matches!(report.result, RunResult::Passed { .. }) {
        panic!("{:#?}", report.result);
    }
    let reached = spec.reached();
    let mut lines = reached
        .lines()
        .skip_while(|l| !l.starts_with("create_person"));
    let applied = lines.nth(1).unwrap_or_else(|| panic!("{reached}"));
    assert!(!applied.trim_start().starts_with("0 "), "{reached}");
}

/// A producer that drops the field the consumer reads breaks what the consumer relies on: an effect
/// violation naming the step that put the event.
#[test]
fn a_dropped_field_is_the_producers_violation() {
    let report = run_src(&source(), "no-user-id", 60);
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
    assert!(f.violation.observed.contains(r#""user":"#), "{f:#?}");
    let steps: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
    assert_eq!(steps, ["sign_up", "create_person"], "{f:#?}");
}

/// What the specification itself puts, that no consumer takes, is a mistake in the specification.
#[test]
fn what_the_specification_puts_and_nothing_takes_is_its_mistake() {
    let src = source().replace(
        "state persons = empty set",
        "state persons = empty set\n\naction put_other() {\n  do eventbridge put new e to eventbridge.shared with source \"test.other\", detail_type \"UserCreated\", detail {}\n}",
    );
    let report = run_src(&src, "correct", 100);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Specification, "{f:#?}");
    assert!(
        f.violation.observed.contains("put by `put_other`"),
        "{f:#?}"
    );
}

/// Two actions that take one event are a mistake in the specification.
#[test]
fn two_takers_are_a_mistake() {
    let src = source().replace(
        "action create_person() {",
        "action also_person() {\n  do sqs deliver from sqs.people_events with source \"test.users\"\n  expect response with deleted true\n}\n\naction create_person() {",
    );
    let result = std::panic::catch_unwind(|| run_src(&src, "correct", 60));
    let message = match result {
        Ok(report) => format!("{:?}", report.result),
        Err(e) => e
            .downcast_ref::<pbt_dsl::SpecMistake>()
            .map(|m| m.0.clone())
            .unwrap_or_default(),
    };
    assert!(message.contains("more than one action takes"), "{message}");
}
