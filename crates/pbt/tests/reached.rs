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

/// Runs `src`, checkout's specification or a copy of it, and returns how many test cases passed and the
/// report of what they reached.
fn run(src: &str, cases: usize) -> (usize, String) {
    let spec = Spec::parse_in("checkout.pbt", src, &dir()).unwrap_or_else(|e| panic!("{e}"));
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
        max_cases: cases,
        ..Config::default()
    };
    let report = stateful::check(&spec, factory, &config, 12);
    let RunResult::Passed { cases } = report.result else {
        panic!("{:#?}", report.result);
    };
    (cases, spec.reached())
}

#[test]
fn a_run_that_passes_counts_the_test_cases_that_applied_each_rule() {
    let src = std::fs::read_to_string(dir().join("checkout.pbt")).expect("checkout.pbt");
    let (cases, reached) = run(&src, 60);
    let mut lines = reached.lines();
    assert_eq!(
        lines.next(),
        Some(format!("How many of the {cases} test cases applied each rule:").as_str()),
        "{reached}"
    );
    // Then what the search of the model found (ADR 0058): a path to every rule, `place`'s included,
    // whose rules read what inventory and payments answer, which the search asks their imitations
    // (ADR 0078).
    let searched = lines.next().expect("the search's line");
    assert!(
        searched
            .starts_with("(a search of the model found a path to 8 of the specification's 8 rules")
            && !searched.contains("could not follow"),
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
        // What the search of the model says of the rule follows it (ADR 0058).
        let rule = rule.split("  (").next().expect(line);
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

/// A rule is shown as written, though names given with `let` are expanded before it is checked (ADR 0054):
/// a condition that is a name, and one that uses a name.
#[test]
fn a_rule_is_shown_as_written() {
    let src = std::fs::read_to_string(dir().join("checkout.pbt")).expect("checkout.pbt");
    let from = "  when id in orders -> expect response with status 200, body orders[id]\n  otherwise         ->";
    assert!(src.contains(from));
    let src = src.replacen(
        from,
        "  let known = id in orders\n  let unknown = id\n  when known -> expect response with status 200, body orders[id]\n  when unknown not in orders and \"->\" != id -> expect response with status 404, body {\"error\": \"not_found\"}\n  otherwise ->",
        1,
    );
    let (_, reached) = run(&src, 20);
    let get_order = &reached[reached.find("\nget_order  ").expect("get_order")..];
    let rules: Vec<&str> = get_order
        .lines()
        .skip(2)
        .take_while(|l| !l.is_empty())
        .map(|l| {
            let rule = l.trim_start().split_once("  ").expect(l).1;
            rule.split("  (").next().expect(l)
        })
        .collect();
    assert_eq!(
        rules,
        [
            "when known",
            "when unknown not in orders and \"->\" != id",
            "otherwise"
        ],
        "{reached}"
    );
}
