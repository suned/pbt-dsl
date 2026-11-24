//! Effect lines about an imitated dependency take patterns, as every effect line does (ADR 0038, 0040,
//! 0053): `any`, which binds for the rule's `afterwards` lines, and objects that end with `...`. Checked
//! with `corpus/fulfilment` run as a host process, its orders cut to one line each, so that the shipment
//! a reservation sends is stated by a line of its own that binds what it sent.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/fulfilment")
}

fn replaced(src: &str, from: &str, to: &str) -> String {
    assert!(src.contains(from), "{from:?} is not in fulfilment.pbt");
    src.replacen(from, to, 1)
}

/// `fulfilment.pbt` with one line in each order. A reservation's shipment is stated by a line that binds
/// its SKU and group, which the rule's `afterwards` line reads, and a shipment sent again by a line that
/// leaves the shipment's other fields open; `order` is what the reservation's line expects of the order.
fn spec(order: &str) -> String {
    let src = std::fs::read_to_string(corpus().join("fulfilment.pbt")).expect("fulfilment.pbt");
    let src = replaced(
        &src,
        "unique by \"sku\" with length between 1 and 2,",
        "unique by \"sku\" with length between 1 and 1,",
    );
    let src = replaced(
        &src,
        "      expect sqs send to sqs.shipments with body s, group id\n    }\n  }",
        "      expect sqs send to sqs.shipments with body {\"order\": s[\"order\"], \"sku\": s[\"sku\"], ...}, group id\n    }\n  }",
    );
    let src = replaced(
        &src,
        "    for each s in shipments {\n      expect sqs send to sqs.shipments with body s, group id\n    }\n",
        &format!(
            "    expect sqs send to sqs.shipments with\n      body {{\"order\": {order}, \"sku\": any sku, \"quantity\": lines[0][\"quantity\"]}},\n      group any group where group == id\n"
        ),
    );
    replaced(
        &src,
        "    afterwards orders[id] becomes {\"status\": \"reserved\", \"lines\": lines, \"shipments\": shipments}",
        "    afterwards orders[id] becomes {\n      \"status\": \"reserved\",\n      \"lines\": lines,\n      \"shipments\": [{\"order\": id, \"sku\": sku, \"quantity\": lines[0][\"quantity\"]}],\n    }",
    )
}

fn run(src: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let spec = Spec::parse_in("fulfilment.pbt", src, &corpus()).unwrap_or_else(|e| panic!("{e}"));
    let options = RunOptions {
        no_isolation: true,
        free_ports: true,
        extra_args: vec!["--variant".into(), "correct".into()],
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

#[test]
fn patterns_bind_and_leave_fields_open() {
    let report = run(&spec("id"), 200);
    match report.result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}"),
    }
}

#[test]
fn a_pattern_no_call_matches_is_an_effect_violation() {
    let report = run(&spec("\"another order\""), 500);
    match report.result {
        RunResult::Failed(f) => assert_eq!(f.violation.kind, Kind::Effect, "{f:#?}"),
        other => panic!("not caught: {other:#?}"),
    }
}
