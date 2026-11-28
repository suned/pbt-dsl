//! `corpus/shop` tested one service at a time (ADR 0031): inventory and payments against their own
//! specifications, and checkout against imitations of the other two made from those specifications, all as
//! host processes. Each bug is found by the specification of the service it lives in, and checkout's calls
//! to the others are effects (ADR 0021), so its bugs are `effect` violations at the line for the call.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir(service: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/shop")
        .join(service)
}

fn run(service: &str, variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir(service).join(format!("{service}.pbt")))
        .expect("the specification");
    run_src(service, &src, variant, cases)
}

fn run_src(
    service: &str,
    src: &str,
    variant: &str,
    cases: usize,
) -> stateful::Report<pbt_dsl::Call> {
    let dir = dir(service);
    let name = format!("{service}.pbt");
    let spec = Spec::parse_in(&name, src, &dir).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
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
    stateful::check(&spec, factory, &config, 12)
}

fn steps(report: &stateful::Report<pbt_dsl::Call>) -> Vec<String> {
    report.steps.iter().map(|c| c.action.clone()).collect()
}

fn passes(service: &str) {
    let report = run(service, "correct", 100);
    let steps = steps(&report);
    match report.result {
        RunResult::Passed { .. } => {}
        other => panic!("{service}: {other:#?}\n{steps:?}"),
    }
}

fn caught(service: &str, variant: &str, kind: Kind) -> (pbt_runtime::Failure, Vec<String>) {
    let report = run(service, variant, 1000);
    let steps = steps(&report);
    match report.result {
        RunResult::Failed(f) => {
            assert_eq!(f.violation.kind, kind, "{variant}: {f:#?}\n{steps:?}");
            (f, steps)
        }
        other => panic!("{variant} not caught by {service}.pbt: {other:#?}"),
    }
}

#[test]
fn correct_services_pass() {
    passes("inventory");
    passes("payments");
    passes("checkout");
}

#[test]
fn oversell() {
    let (f, steps) = caught("inventory", "oversell", Kind::Response);
    assert!(steps.len() <= 3, "{f:#?}\n{steps:?}");
}

#[test]
fn exact_balance_declined() {
    let (f, steps) = caught("payments", "exact-balance-declined", Kind::Response);
    assert_eq!(steps, ["set_balance", "charge"], "{f:#?}");
}

#[test]
fn refund_not_idempotent() {
    let (f, steps) = caught("payments", "refund-not-idempotent", Kind::Response);
    assert!(steps.len() <= 5, "{f:#?}\n{steps:?}");
}

#[test]
fn no_release_on_refusal() {
    let (f, steps) = caught("checkout", "no-release-on-refusal", Kind::Effect);
    assert!(steps.len() <= 2, "{f:#?}\n{steps:?}");
}

#[test]
fn stale_price() {
    let (f, steps) = caught("checkout", "stale-price", Kind::Effect);
    assert!(steps.len() <= 4, "{f:#?}\n{steps:?}");
}

#[test]
fn charge_unit_price() {
    let (f, steps) = caught("checkout", "charge-unit-price", Kind::Effect);
    assert!(steps.len() <= 3, "{f:#?}\n{steps:?}");
}

#[test]
fn bugs_of_other_services_pass_each_service() {
    // A bug in inventory or payments is not checkout's: its imitations answer as their specifications say.
    for variant in [
        "oversell",
        "exact-balance-declined",
        "refund-not-idempotent",
    ] {
        let report = run("checkout", variant, 100);
        assert!(
            matches!(report.result, RunResult::Passed { .. }),
            "{variant}: {:#?}",
            report.result
        );
    }
}

// A call line outside the rules is taken whether or not it binds a value for them (ADR 0031): here the
// stock is read before every placement, and the rules test the model instead of the answer.
#[test]
fn a_call_line_outside_the_rules_that_binds_nothing_is_taken() {
    let src =
        std::fs::read_to_string(dir("checkout").join("checkout.pbt")).expect("the specification");
    let src = src
        .replacen(
            r#"expect http GET "/stock/{sku}" to inventory.api answered with status any found"#,
            r#"expect http GET "/stock/{sku}" to inventory.api"#,
            1,
        )
        .replacen(
            "when found == 404 ->",
            "when sku not in inventory.stock ->",
            1,
        );
    let report = run_src("checkout", &src, "correct", 100);
    let steps = steps(&report);
    match report.result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}\n{steps:?}"),
    }
}
