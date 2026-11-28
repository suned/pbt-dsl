//! Several specifications run together, each live (ADR 0063): a users service, whose specification imitates
//! the people service from its own, and the people service, whose specification is named too. What users
//! sends people is read back into people's actions and checked against people's model, and what users'
//! specification reads of people is people's own state.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/together")
}

fn run(variant: &str, cases: usize) -> (stateful::Report<pbt_dsl::Call>, Spec) {
    let spec = Spec::load_together(&[dir().join("users.pbt"), dir().join("people.pbt")])
        .unwrap_or_else(|e| panic!("{e}"));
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

/// Both hold together: what users sends people is people's action, and users' lookups see people's state.
#[test]
fn two_live_specifications_hold_together() {
    let (report, spec) = run("correct", 40);
    if !matches!(report.result, RunResult::Passed { .. }) {
        panic!("{:#?}", report.result);
    }
    let reached = spec.reached();
    let applied = |header: &str, line: usize| {
        let mut lines = reached.lines().skip_while(|l| !l.starts_with(header));
        let applied = lines.nth(line).unwrap_or_else(|| panic!("{reached}"));
        !applied.trim_start().starts_with("0 ")
    };
    assert!(applied("users: look_up", 1), "{reached}");
    assert!(applied("people: profile", 1), "{reached}");
    assert!(!reached.contains("users__people"), "{reached}");
}

/// People answering an addition from users otherwise than its specification says is people's violation.
#[test]
fn a_live_answer_against_the_receivers_specification_is_the_receivers_violation() {
    let (report, _) = run("created", 40);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "{f:#?}");
    assert_eq!(f.violation.check, "people: add", "{f:#?}");
}

/// Users sending people a request no action of people's specification reads is users' violation.
#[test]
fn a_request_the_receiver_does_not_read_is_the_senders_violation() {
    let (report, _) = run("misspelt", 40);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Effect, "{f:#?}");
    assert_eq!(f.violation.check, "users: sign_up", "{f:#?}");
    assert!(
        f.violation
            .observed
            .contains("POST /adds, which no action of"),
        "{f:#?}"
    );
}

/// Each specification's names are its own, and reports name what belongs to which.
#[test]
fn each_specifications_names_are_its_own() {
    let spec = Spec::load_together(&[dir().join("users.pbt"), dir().join("people.pbt")])
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(spec.name(), "users, people");
    assert_eq!(
        spec.actions(),
        [
            "users: sign_up",
            "users: look_up",
            "people: add",
            "people: profile"
        ]
    );
}
