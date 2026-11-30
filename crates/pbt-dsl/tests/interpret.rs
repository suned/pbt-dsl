//! Runs the kv-store specification against an in-memory fake of the service, with and without a planted
//! bug, to test the interpreter without starting any processes.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

const KV_STORE: &str = include_str!("../../../corpus/kv-store/kv-store.pbt");

/// A fake kv-store. With `stale_overwrite`, a PUT to an existing key keeps the old value.
#[derive(Clone, Default)]
struct KvStore {
    store: Arc<Mutex<BTreeMap<String, String>>>,
    stale_overwrite: bool,
}

impl Handler for KvStore {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let body = body.to_string();
        let mut store = self.store.lock().unwrap();
        if path == "/size" {
            return (200, store.len().to_string());
        }
        let key = path.strip_prefix("/kv/").expect("a /kv/ path").to_string();
        match method {
            "PUT" if store.contains_key(&key) => {
                if !self.stale_overwrite {
                    store.insert(key, body);
                }
                (200, String::new())
            }
            "PUT" => {
                store.insert(key, body);
                (201, String::new())
            }
            "GET" => match store.get(&key) {
                Some(v) => (200, v.clone()),
                None => (404, String::new()),
            },
            "DELETE" => match store.remove(&key) {
                Some(_) => (204, String::new()),
                None => (404, String::new()),
            },
            _ => (405, String::new()),
        }
    }
}

fn run(stale_overwrite: bool) -> stateful::Report<pbt_dsl::Call> {
    let spec = Spec::parse("kv-store.pbt", KV_STORE).unwrap();
    let config = Config {
        seed: 0,
        max_cases: 300,
        ..Config::default()
    };
    stateful::check(
        &spec,
        || {
            spec.ports(Box::new(Fake(KvStore {
                stale_overwrite,
                ..KvStore::default()
            })))
        },
        &config,
        20,
    )
}

#[test]
fn a_correct_service_passes() {
    let report = run(false);
    assert!(
        matches!(report.result, RunResult::Passed { cases: 300 }),
        "{:?}",
        report.result
    );
}

#[test]
fn a_planted_bug_is_caught_and_shrunk() {
    let report = run(true);
    let RunResult::Failed(failure) = report.result else {
        panic!("not caught: {:?}", report.result)
    };
    assert_eq!(failure.violation.kind, Kind::Response);
    assert_eq!(failure.violation.check, "get");
    let steps: Vec<String> = report
        .steps
        .iter()
        .map(|c| {
            let args: Vec<String> = c.args.iter().map(|(_, v)| v.to_string()).collect();
            format!("{} {}", c.action, args.join(" "))
        })
        .collect();
    assert_eq!(steps, [r#"put "A" "0""#, r#"put "A" """#, r#"get "A""#]);
    assert_eq!(failure.violation.expected, r#"status 200, body """#);
    assert_eq!(failure.violation.observed, r#"status 200, body "0""#);
}
