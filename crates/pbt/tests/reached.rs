//! What a run reached (ADR 0056): after a run that passes, how many of its test cases applied each rule of
//! each action, of the specification and of each dependency imitated from its specification. Checked with
//! `corpus/shop`'s checkout, against imitations of inventory and payments, as host processes.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/shop/checkout")
}

#[test]
fn a_run_that_passes_counts_the_test_cases_that_applied_each_rule() {
    let src = std::fs::read_to_string(dir().join("checkout.pbt")).expect("checkout.pbt");
    let spec = Spec::parse_in("checkout.pbt", &src, &dir()).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        extra_args: vec!["--variant".into(), "correct".into()],
        ..RunOptions::default()
    };
    let (factory, _) =
        pbt::sut_factory(&spec, &dir(), &options).unwrap_or_else(|e| panic!("set up: {e:?}"));
    let config = Config {
        seed: 0,
        max_cases: 60,
        ..Config::default()
    };
    let report = stateful::check(&spec, factory, &config, 12);
    let RunResult::Passed { cases } = report.result else {
        panic!("{:#?}", report.result);
    };
    let reached = spec.reached();
    let mut lines = reached.lines();
    assert_eq!(
        lines.next(),
        Some(format!("How many of the {cases} test cases applied each rule:").as_str()),
        "{reached}"
    );

    // Each action under its name and line, the specification's first, then each dependency's, and each
    // rule as a count of test cases, at most all of them, and the rule as written.
    let place = src
        .lines()
        .position(|l| l.starts_with("action place("))
        .expect("place")
        + 1;
    assert!(
        reached.contains(&format!("\nplace  (checkout.pbt:{place})\n")),
        "{reached}"
    );
    let inventory = reached.find("\ninventory: ").expect("inventory's actions");
    assert!(reached.find("\nplace  ").unwrap() < inventory, "{reached}");
    assert!(
        reached.contains("(../inventory/inventory.pbt:"),
        "{reached}"
    );
    let mut applied = 0;
    for line in lines.filter(|l| l.starts_with(' ')) {
        let (count, rule) = line.trim_start().split_once("  ").expect(line);
        let count: usize = count.parse().expect(line);
        assert!(count <= cases, "{line}");
        assert!(
            rule == "otherwise" || rule == "(no rules)" || rule.starts_with("when "),
            "{line}"
        );
        applied += count;
    }
    assert!(applied > 0, "{reached}");
    // The imitated dependencies applied rules of their own, while checkout called them.
    let dependencies = &reached[inventory..];
    assert!(
        dependencies
            .lines()
            .filter(|l| l.starts_with(' '))
            .any(|l| !l.trim_start().starts_with("0 ")),
        "{reached}"
    );
}
