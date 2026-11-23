//! Functions behind an imitated API Gateway WebSocket API (ADR 0048), run as host processes: the gateway
//! holds each client's WebSocket, invokes `socket` for `$connect`, each message and `$disconnect`, and sends
//! the client only what is posted through the Management API, which `publisher` uses to reach every
//! subscriber. A client that goes away may cause no `$disconnect`, and a post to it answers `410`.

use std::path::{Path, PathBuf};

use pbt::RunOptions;
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/websocket")
}

fn run(variant: &str, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let src = std::fs::read_to_string(dir().join("websocket.pbt")).expect("websocket.pbt");
    let spec = Spec::parse_in("websocket.pbt", &src, &dir()).expect("a correct specification");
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
    let report = run("correct", 20);
    let steps: Vec<String> = report
        .steps
        .iter()
        .map(|c| format!("{} {:?}", c.action, c.args))
        .collect();
    match report.result {
        RunResult::Passed { .. } => {}
        other => panic!("{other:#?}\n{steps:#?}"),
    }
}

#[test]
fn ack_in_response() {
    let report = run("ack-in-response", 30);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    assert_eq!(f.violation.kind, Kind::Response, "{f:#?}");
    assert_eq!(f.violation.check, "subscribe", "{f:#?}");
    let steps: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
    assert_eq!(steps, ["subscribe"]);
}

#[test]
fn stale_stops_fanout() {
    let report = run("stale-stops-fanout", 100);
    let RunResult::Failed(f) = &report.result else {
        panic!("not caught: {:?}", report.result);
    };
    // The notice is not deleted: the post to the subscriber that went without a `$disconnect` answered
    // 410, and the function failed.
    assert_eq!(f.violation.check, "sqs deliver on notices", "{f:#?}");
    assert_eq!(f.violation.observed, "deleted false", "{f:#?}");
    let mut steps: Vec<(&str, &[&str])> = report
        .steps
        .iter()
        .map(|c| (c.action.as_str(), c.departures.as_slice()))
        .collect();
    // The notice may be sent at any time before it is published.
    let notice = steps
        .iter()
        .position(|(a, _)| *a == "notice")
        .expect("a notice");
    steps.remove(notice);
    assert_eq!(
        steps,
        [
            ("subscribe", &[][..]),
            ("leave", &["no $disconnect"]),
            ("publish", &[]),
        ],
        "{f:#?}"
    );
}
