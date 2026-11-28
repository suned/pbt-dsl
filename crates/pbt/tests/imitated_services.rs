//! A dependency imitated from a specification of several services (ADR 0061, 0062): a shop, run as a host
//! process, uses a store's `admin` and `api` functions, each at its own function URL, which the framework
//! places and the shop's `env` names with `{store.<service>.<port>}`.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/twoports")
}

fn run(variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir().join("shop.pbt")).expect("shop.pbt");
    let spec = Spec::parse_in("shop.pbt", &src, &dir()).unwrap_or_else(|e| panic!("{e}"));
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
fn each_service_answers_at_its_own_address() {
    match run("correct", 40).result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

/// A request sent to the wrong service of the dependency is matched against that service's actions, none
/// of which reads it.
#[test]
fn a_request_to_the_wrong_service_is_read_by_none_of_its_actions() {
    let report = run("swapped", 40);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Imitation, "{f:#?}");
    assert!(f.violation.observed.contains("POST /has"), "{f:#?}");
}

#[test]
fn a_dependency_with_several_services_has_no_one_address() {
    let src = std::fs::read_to_string(dir().join("shop.pbt"))
        .expect("shop.pbt")
        .replace("{store.api.public}", "{store}");
    let error = Spec::parse_in("shop.pbt", &src, &dir()).expect_err("a mistake");
    assert!(
        error.contains("`store` is reached at several ports; name one: `{store.api.public}`, `{store.admin.public}`"),
        "{error}"
    );
}
