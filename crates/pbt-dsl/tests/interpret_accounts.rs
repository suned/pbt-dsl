//! Runs the accounts specification (ADR 0015) against an in-memory fake of the service: JSON bodies, ids
//! the service chooses, `one of`, rule blocks with `becomes`, and contradictions found while running.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};
use serde_json::{Value as Json, json};

const ACCOUNTS: &str = include_str!("../../../corpus/accounts/accounts.pbt");

#[derive(Clone, Copy, Default, PartialEq)]
enum Bug {
    #[default]
    None,
    SelfTransfer,
    Thousands,
    ReusedId,
    ExtraField,
}

#[derive(Clone, Default)]
struct Accounts {
    state: Arc<Mutex<(BTreeMap<i64, i64>, i64)>>,
    bug: Bug,
}

impl Accounts {
    fn balance(&self, b: i64) -> Json {
        if self.bug == Bug::Thousands && b >= 1000 {
            json!(format!("{},{:03}", b / 1000, b % 1000))
        } else {
            json!(b)
        }
    }
}

fn error(status: u16, code: &str) -> (u16, String) {
    (status, json!({ "error": code }).to_string())
}

impl Handler for Accounts {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut guard = self.state.lock().unwrap();
        let (balances, next) = &mut *guard;
        let body: Json = serde_json::from_str(body).unwrap_or(Json::Null);
        let field = |name: &str| body.get(name).and_then(Json::as_i64);
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (method, parts.as_slice()) {
            ("POST", ["accounts"]) => {
                let id = if self.bug == Bug::ReusedId {
                    balances.len() as i64 + 1
                } else {
                    *next += 1;
                    *next
                };
                balances.insert(id, 0);
                let mut account = json!({ "id": id, "balance": 0 });
                if self.bug == Bug::ExtraField {
                    account["currency"] = json!("DKK");
                }
                (201, account.to_string())
            }
            ("GET", ["accounts", id]) => match balances.get(&id.parse().unwrap_or(0)) {
                Some(b) => {
                    let id: i64 = id.parse().unwrap();
                    (
                        200,
                        json!({ "id": id, "balance": self.balance(*b) }).to_string(),
                    )
                }
                None => error(404, "not_found"),
            },
            ("DELETE", ["accounts", id]) => {
                let id: i64 = id.parse().unwrap_or(0);
                match balances.get(&id) {
                    None => error(404, "not_found"),
                    Some(0) => {
                        balances.remove(&id);
                        (204, String::new())
                    }
                    Some(_) => error(409, "balance_not_zero"),
                }
            }
            ("POST", ["accounts", id, op]) => {
                let Some(n) = field("amount") else {
                    return error(400, "invalid_request");
                };
                if n <= 0 {
                    return error(400, "invalid_amount");
                }
                let Some(b) = balances.get_mut(&id.parse().unwrap_or(0)) else {
                    return error(404, "not_found");
                };
                if *op == "withdraw" {
                    if n > *b {
                        return error(409, "insufficient_funds");
                    }
                    *b -= n;
                } else {
                    *b += n;
                }
                let b = *b;
                (200, json!({ "balance": self.balance(b) }).to_string())
            }
            ("POST", ["transfers"]) => {
                let (Some(from), Some(to), Some(n)) = (field("from"), field("to"), field("amount"))
                else {
                    return error(400, "invalid_request");
                };
                if n <= 0 {
                    return error(400, "invalid_amount");
                }
                let (Some(&fb), Some(&tb)) = (balances.get(&from), balances.get(&to)) else {
                    return error(404, "not_found");
                };
                if n > fb {
                    return error(409, "insufficient_funds");
                }
                if self.bug == Bug::SelfTransfer {
                    balances.insert(from, fb - n);
                    balances.insert(to, tb + n);
                } else {
                    *balances.get_mut(&from).unwrap() -= n;
                    *balances.get_mut(&to).unwrap() += n;
                }
                let body = json!({
                    "from_balance": self.balance(balances[&from]),
                    "to_balance": self.balance(balances[&to]),
                });
                (200, body.to_string())
            }
            _ => error(404, "not_found"),
        }
    }
}

fn run(src: &str, bug: Bug) -> stateful::Report<Call> {
    let spec = Spec::parse("accounts.pbt", src).unwrap();
    let config = Config {
        seed: 0,
        max_cases: 300,
        ..Config::default()
    };
    stateful::check(
        &spec,
        || {
            spec.ports(Box::new(Fake(Accounts {
                bug,
                ..Accounts::default()
            })))
        },
        &config,
        20,
    )
}

fn steps(report: &stateful::Report<Call>) -> Vec<String> {
    report
        .steps
        .iter()
        .map(|c| {
            let args: Vec<String> = c.args.iter().map(|(_, v)| v.to_string()).collect();
            format!("{} {}", c.action, args.join(" "))
                .trim_end()
                .to_string()
        })
        .collect()
}

fn failure(src: &str, bug: Bug) -> (pbt_runtime::Failure, Vec<String>) {
    let report = run(src, bug);
    let steps = steps(&report);
    match report.result {
        RunResult::Failed(f) => (f, steps),
        other => panic!("not caught: {other:?}"),
    }
}

#[test]
fn a_correct_service_passes() {
    let report = run(ACCOUNTS, Bug::None);
    assert!(
        matches!(report.result, RunResult::Passed { cases: 300 }),
        "{:?}\n{:?}",
        report.result,
        steps(&report)
    );
}

#[test]
fn a_self_transfer_that_creates_money_is_caught() {
    let (f, steps) = failure(ACCOUNTS, Bug::SelfTransfer);
    assert_eq!(f.violation.kind, Kind::Response);
    assert_eq!(f.violation.check, "transfer");
    assert_eq!(steps, ["open", "deposit 1 1", "transfer 1 1 1"]);
    assert_eq!(
        f.violation.expected,
        r#"status 200, body {"from_balance": 1, "to_balance": 1}"#
    );
    assert_eq!(
        f.violation.observed,
        r#"status 200, body {"from_balance":2,"to_balance":2}"#
    );
}

#[test]
fn a_number_returned_as_text_is_caught() {
    let (f, steps) = failure(ACCOUNTS, Bug::Thousands);
    assert_eq!(f.violation.kind, Kind::Response);
    assert_eq!(steps, ["open", "deposit 1 1000"]);
    assert_eq!(
        f.violation.observed,
        r#"status 200, body {"balance":"1,000"}"#
    );
}

#[test]
fn a_reused_id_fails_the_where_condition() {
    let (f, steps) = failure(ACCOUNTS, Bug::ReusedId);
    assert_eq!(f.violation.check, "open");
    assert_eq!(steps, ["open", "close 1", "open"]);
    assert_eq!(
        f.violation.expected,
        r#"status 201, body {"id": any, "balance": 0} where id > 0 and id not in issued"#
    );
    assert_eq!(
        f.violation.observed,
        r#"status 201, body {"id":1,"balance":0}, where id is 1"#
    );
}

#[test]
fn objects_match_exactly_unless_they_end_with_rest() {
    let (f, _) = failure(ACCOUNTS, Bug::ExtraField);
    assert_eq!(f.violation.check, "open");

    let open = r#"body {"id": any id where id > 0 and id not in issued, "balance": 0}"#;
    let with_rest = ACCOUNTS.replacen(
        open,
        r#"body {"id": any id where id > 0 and id not in issued, "balance": 0, ...}"#,
        1,
    );
    let report = run(&with_rest, Bug::ExtraField);
    assert!(
        matches!(report.result, RunResult::Passed { .. }),
        "{:?}",
        report.result
    );
}

#[test]
fn an_invariant_the_model_breaks_stops_the_run_before_its_first_test_case() {
    let line = "    afterwards balances[source] becomes balances[source] - amount\n";
    assert!(ACCOUNTS.contains(line));
    let without = ACCOUNTS.replacen(line, "", 1);
    let cases = Arc::new(Mutex::new(0));
    let spec = Spec::parse("accounts.pbt", &without).unwrap();
    let counted = Arc::clone(&cases);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stateful::check(
            &spec,
            || {
                *counted.lock().unwrap() += 1;
                spec.ports(Box::new(Fake(Accounts::default())))
            },
            &Config::default(),
            20,
        )
    }))
    .expect_err("stops");
    let mistake = stopped
        .downcast_ref::<pbt_dsl::SpecMistake>()
        .expect("a mistake");
    assert!(
        mistake.0.starts_with(
            "in `balances_add_up`: the model breaks it, with no service running, after\n"
        ),
        "{}",
        mistake.0
    );
    assert_eq!(*cases.lock().unwrap(), 0);
}

#[test]
fn contradicting_postconditions_are_a_mistake_in_the_specification() {
    let rule = "  when source == target          -> {\n    expect response with\n      status 200,\n      body {\"from_balance\": balances[source], \"to_balance\": balances[source]}\n  }\n";
    assert!(ACCOUNTS.contains(rule));
    let without = ACCOUNTS.replacen(rule, "", 1);
    let (f, steps) = failure(&without, Bug::None);
    assert_eq!(f.violation.kind, Kind::Specification);
    assert_eq!(f.violation.check, "transfer");
    assert_eq!(steps, ["open", "deposit 1 1", "transfer 1 1 1"]);
}
