//! `corpus/deposits` against its payment provider imitated from `provider.pbt` (ADR 0031), with the
//! provider's webhooks sent as it owes them (ADR 0052), run as a host process. Without a VM the service's
//! analytics cannot be observed, so the specification's lines for them are left out here; the corpus's own
//! test runs it whole, in a VM.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/deposits")
}

/// `deposits.pbt` without the lines for analytics, each an `expect http POST "/capture"` line and the
/// line of its body after it.
fn without_analytics(src: &str) -> String {
    let mut out = Vec::new();
    let mut lines = src.lines();
    while let Some(line) = lines.next() {
        if line
            .trim_start()
            .starts_with("expect http POST \"/capture\"")
        {
            lines.next();
            continue;
        }
        out.push(line);
    }
    out.join("\n")
}

fn run(variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    run_edited(variant, cases, |src| src.to_string())
}

/// As `run`, with the specification changed by `edit` first.
fn run_edited(
    variant: &str,
    cases: usize,
    edit: impl Fn(&str) -> String,
) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(corpus().join("deposits.pbt")).expect("deposits.pbt");
    let spec = Spec::parse_in("deposits.pbt", &edit(&without_analytics(&src)), &corpus())
        .unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        extra_args: vec!["--variant".into(), variant.into()],
        ..RunOptions::default()
    };
    let (factory, _) =
        pbt::sut_factory(&spec, &corpus(), &options).unwrap_or_else(|e| panic!("set up: {e:?}"));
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

#[test]
fn correct() {
    let report = run("correct", 100);
    let steps = steps(&report);
    match report.result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}\n{steps:?}"),
    }
}

fn caught(variant: &str, kind: Kind) -> (pbt_runtime::Failure, Vec<String>) {
    let report = run(variant, 500);
    let steps = steps(&report);
    match report.result {
        RunResult::Failed(f) => {
            assert_eq!(f.violation.kind, kind, "{variant}: {f:#?}\n{steps:?}");
            (f, steps)
        }
        other => panic!("{variant} not caught: {other:#?}"),
    }
}

#[test]
fn declined_as_paid() {
    let (_, steps) = caught("declined-as-paid", Kind::Response);
    assert_eq!(steps, ["create"]);
}

#[test]
fn unsigned_accepted() {
    let (_, steps) = caught("unsigned-accepted", Kind::Response);
    assert_eq!(steps, ["forged"]);
}

#[test]
fn duplicate_credit() {
    let (f, steps) = caught("duplicate-credit", Kind::Response);
    assert_eq!(steps.len(), 4, "{f:#?}\n{steps:?}");
    assert_eq!(steps[0], "create");
    assert_eq!(steps[3], "balance");
}

// Its known minimal case is `create`, the succeeded report, the processing one, `get`. Shrinking may stop at
// one step more that ends with `balance`, the succeeded report sent again after the processing one, from
// which `get` needs two changes at once.
#[test]
fn late_processing() {
    let (f, steps) = caught("late-processing", Kind::Response);
    assert!(steps.len() <= 5, "{f:#?}\n{steps:?}");
}

#[test]
fn ordered_event_ids() {
    let (f, steps) = caught("ordered-event-ids", Kind::Response);
    assert_eq!(steps.len(), 4, "{f:#?}\n{steps:?}");
    assert!(["get", "balance"].contains(&steps[3].as_str()), "{steps:?}");
}

/// A call to the provider that the specification expects and the service never makes is reported with the
/// line as written, although the line binds `id` and uses it again: with no call to bind it, `id` has no
/// value to show.
#[test]
fn a_missing_call_shows_the_names_it_would_bind() {
    let report = run_edited("correct", 20, |src| {
        src.replace(r#""currency": "dkk""#, r#""currency": "eur""#)
    });
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Effect, "{f:#?}");
    assert!(
        f.violation
            .expected
            .contains(r#""metadata": {"deposit": id}"#),
        "{f:#?}"
    );
}
