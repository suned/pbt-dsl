//! How fast each of the corpus's planted bugs is found, and how well it shrinks, over many seeds, against
//! in-memory fakes of the corpus services (ADR 0018). It measures the generators and the shrinker, so run it
//! before and after changing either:
//!
//! ```sh
//! devbox run -- cargo test --release -p pbt-dsl --test detection -- --ignored --nocapture
//! ```

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runtime::stateful;
use pbt_runtime::{Config, RunResult};
use serde_json::{Value as Json, json};

const KV_STORE: &str = include_str!("../../../corpus/kv-store/kv-store.pbt");
const ACCOUNTS: &str = include_str!("../../../corpus/accounts/accounts.pbt");

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum KvBug {
    #[default]
    None,
    EmptyValueCrash,
    DeleteNoop,
    StaleOverwrite,
    SizeOvercount,
}

#[derive(Clone, Default)]
struct KvStore {
    state: Arc<Mutex<(BTreeMap<String, String>, usize)>>,
    bug: KvBug,
}

impl Handler for KvStore {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut guard = self.state.lock().unwrap();
        let (store, size) = &mut *guard;
        if path == "/size" {
            return (200, size.to_string());
        }
        let key = path.strip_prefix("/kv/").unwrap().to_string();
        match method {
            "PUT" => {
                if self.bug == KvBug::EmptyValueCrash && body.is_empty() {
                    return (500, String::new());
                }
                if let Some(stored) = store.get_mut(&key) {
                    if self.bug == KvBug::SizeOvercount {
                        *size += 1;
                    }
                    if self.bug != KvBug::StaleOverwrite {
                        *stored = body.into();
                    }
                    (200, String::new())
                } else {
                    store.insert(key, body.into());
                    *size += 1;
                    (201, String::new())
                }
            }
            "GET" => match store.get(&key) {
                Some(v) => (200, v.clone()),
                None => (404, String::new()),
            },
            _ => {
                if !store.contains_key(&key) {
                    return (404, String::new());
                }
                if self.bug != KvBug::DeleteNoop {
                    store.remove(&key);
                }
                *size -= 1;
                (204, String::new())
            }
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Bug {
    #[default]
    None,
    SelfTransfer,
    Thousands,
    ReusedId,
    ExtraField,
    ZeroDeposit,
    ExactWithdraw,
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
                if n < 0 || (n == 0 && self.bug != Bug::ZeroDeposit) {
                    return error(400, "invalid_amount");
                }
                let Some(b) = balances.get_mut(&id.parse().unwrap_or(0)) else {
                    return error(404, "not_found");
                };
                if *op == "withdraw" {
                    if n > *b || (self.bug == Bug::ExactWithdraw && n == *b) {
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
                if n < 0 || (n == 0 && self.bug != Bug::ZeroDeposit) {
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

fn check<H: Handler>(
    src: &str,
    seed: u64,
    cases: usize,
    make: impl Fn() -> H,
) -> stateful::Report<Call> {
    let spec = Spec::parse("spec.pbt", src).unwrap();
    let config = Config {
        seed,
        max_cases: cases,
        ..Config::default()
    };
    stateful::check(&spec, || spec.ports(Box::new(Fake(make()))), &config, 20)
}

const SEEDS: u64 = 100;
const BUDGET: usize = 3000;

struct Row {
    name: &'static str,
    minimal_steps: usize,
    found: Vec<usize>,
    shrinks: Vec<usize>,
    minimal: usize,
}

fn measure<H: Handler + Sync>(
    name: &'static str,
    src: &str,
    minimal_steps: usize,
    make: impl Fn() -> H + Sync,
) -> Row {
    let results: Vec<Option<(usize, usize, usize)>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..SEEDS)
            .map(|seed| {
                let make = &make;
                s.spawn(move || {
                    let report = check(src, seed, BUDGET, make);
                    match report.result {
                        RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. } => {
                            Some((f.cases_to_detect, f.shrink_attempts, report.steps.len()))
                        }
                        RunResult::Passed { .. } => None,
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let hits: Vec<_> = results.iter().flatten().collect();
    Row {
        name,
        minimal_steps,
        found: hits.iter().map(|h| h.0).collect(),
        shrinks: hits.iter().map(|h| h.1).collect(),
        minimal: hits.iter().filter(|h| h.2 <= minimal_steps).count(),
    }
}

fn percentile(v: &[usize], p: f64) -> String {
    if v.is_empty() {
        return "-".into();
    }
    let mut v = v.to_vec();
    v.sort();
    v[((v.len() - 1) as f64 * p).round() as usize].to_string()
}

#[test]
#[ignore]
fn detection() {
    let rows = vec![
        measure("kv empty-value-crash", KV_STORE, 1, || KvStore {
            bug: KvBug::EmptyValueCrash,
            ..Default::default()
        }),
        measure("kv delete-noop", KV_STORE, 3, || KvStore {
            bug: KvBug::DeleteNoop,
            ..Default::default()
        }),
        measure("kv stale-overwrite", KV_STORE, 3, || KvStore {
            bug: KvBug::StaleOverwrite,
            ..Default::default()
        }),
        measure("kv size-overcount", KV_STORE, 3, || KvStore {
            bug: KvBug::SizeOvercount,
            ..Default::default()
        }),
        measure("acc zero-deposit", ACCOUNTS, 1, || Accounts {
            bug: Bug::ZeroDeposit,
            ..Default::default()
        }),
        measure("acc exact-withdraw", ACCOUNTS, 3, || Accounts {
            bug: Bug::ExactWithdraw,
            ..Default::default()
        }),
        measure("acc self-transfer", ACCOUNTS, 3, || Accounts {
            bug: Bug::SelfTransfer,
            ..Default::default()
        }),
        measure("acc reused-id", ACCOUNTS, 3, || Accounts {
            bug: Bug::ReusedId,
            ..Default::default()
        }),
        measure("acc thousands", ACCOUNTS, 2, || Accounts {
            bug: Bug::Thousands,
            ..Default::default()
        }),
    ];
    println!("{SEEDS} seeds, up to {BUDGET} cases");
    println!(
        "{:<22} {:>6} {:>7} {:>7} {:>7} {:>7} {:>8} {:>9}",
        "bug", "found", "median", "p90", "≤100", "≤300", "shrinks", "minimal"
    );
    for r in &rows {
        let within = |n: usize| r.found.iter().filter(|&&c| c <= n).count();
        println!(
            "{:<22} {:>6} {:>7} {:>7} {:>7} {:>7} {:>8} {:>6}/{}",
            r.name,
            r.found.len(),
            percentile(&r.found, 0.5),
            percentile(&r.found, 0.9),
            within(100),
            within(300),
            percentile(&r.shrinks, 0.5),
            r.minimal,
            r.found.len()
        );
        let _ = r.minimal_steps;
    }
    // False alarms on the correct services.
    let kv = measure("kv correct", KV_STORE, 0, KvStore::default);
    let acc = measure("acc correct", ACCOUNTS, 0, Accounts::default);
    println!(
        "false alarms: kv {} / {SEEDS}, accounts {} / {SEEDS}",
        kv.found.len(),
        acc.found.len()
    );
}
