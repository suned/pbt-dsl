//! How fast each of the corpus's planted bugs is found, and how well it shrinks, over many seeds, against
//! in-memory fakes of the corpus services (ADR 0018). It measures the generators and the shrinker, so run it
//! before and after changing either:
//!
//! ```sh
//! devbox run -- cargo test --release -p pbt-dsl --test detection -- --ignored --nocapture
//! ```
//!
//! `loyalty` measures the loyalty entry's bugs, several services against the framework's imitations, over
//! `PBT_SEEDS` seeds (default 20), with the budgets of their corpus tests. `PBT_BUG` selects one bug by the
//! end of its name, and `PBT_EACH_SEED` prints how each seed went, to compare two versions seed by seed.

mod common;
#[path = "detection/loyalty.rs"]
mod loyalty;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runtime::stateful;
use pbt_runtime::{Config, RunResult};
use serde_json::{Value as Json, json};

const KV_STORE: &str = include_str!("../../../corpus/kv-store/kv-store.pbt");
const LOYALTY: &str = include_str!("../../../corpus/loyalty/loyalty.pbt");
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
    measure_runs(name, minimal_steps, SEEDS, |seed| {
        check(src, seed, BUDGET, &make)
    })
}

/// How `run`, given a seed, finds and shrinks a bug over `seeds` seeds, in parallel.
fn measure_runs(
    name: &'static str,
    minimal_steps: usize,
    seeds: u64,
    run: impl Fn(u64) -> stateful::Report<Call> + Sync,
) -> Row {
    let results: Vec<Option<(usize, usize, usize)>> = std::thread::scope(|s| {
        let only: Option<u64> = std::env::var("PBT_SEED")
            .ok()
            .map(|s| s.parse().expect("PBT_SEED is a number"));
        let handles: Vec<_> = (0..seeds)
            .filter(|seed| only.is_none_or(|o| o == *seed))
            .map(|seed| {
                let run = &run;
                s.spawn(move || {
                    let report = run(seed);
                    if std::env::var_os("PBT_EACH_SEED").is_some() {
                        let found = match &report.result {
                            RunResult::Failed(f)
                            | RunResult::Nondeterministic { failure: f, .. } => {
                                format!(
                                    "found at {}, {} shrinks",
                                    f.cases_to_detect, f.shrink_attempts
                                )
                            }
                            RunResult::Passed { .. } => "passed".into(),
                        };
                        println!("{name} seed {seed}: {found}, {} steps", report.steps.len());
                        if std::env::var_os("PBT_SHOW_STEPS").is_some() {
                            for step in &report.steps {
                                println!("{name} seed {seed}:   {step:?}");
                            }
                            if let RunResult::Failed(f)
                            | RunResult::Nondeterministic { failure: f, .. } = &report.result
                            {
                                println!("{name} seed {seed}:   {:?}", f.violation);
                            }
                        }
                    }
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

#[test]
#[ignore]
fn loyalty() {
    let seeds =
        std::env::var("PBT_SEEDS").map_or(20, |s| s.parse().expect("PBT_SEEDS is a number"));
    // Each bug with the known minimal case's steps and its corpus test's budget of test cases.
    let bugs = [
        (
            "loyalty parcels-over-ten",
            loyalty::Bug::ParcelsOverTen,
            1,
            500,
        ),
        ("loyalty count-not-set", loyalty::Bug::CountNotSet, 4, 1000),
        (
            "loyalty award-per-delivery",
            loyalty::Bug::AwardPerDelivery,
            7,
            4000,
        ),
        (
            "loyalty refund-before-award",
            loyalty::Bug::RefundBeforeAward,
            8,
            2000,
        ),
        (
            "loyalty error-swallowed",
            loyalty::Bug::ErrorSwallowed,
            4,
            1000,
        ),
        (
            "loyalty expiry-from-now",
            loyalty::Bug::ExpiryFromNow,
            7,
            2000,
        ),
    ];
    let only = std::env::var("PBT_BUG").ok();
    // At most this many runs at once, each with its imitations' and its consumer's threads and sockets.
    let permits = (std::sync::Mutex::new(48usize), std::sync::Condvar::new());
    let run = |bug, cases, seed| {
        let (count, freed) = &permits;
        let mut left = freed
            .wait_while(count.lock().unwrap(), |n| *n == 0)
            .unwrap();
        *left -= 1;
        drop(left);
        // Handed back however the run ends, so that a panicking run does not hold up the rest.
        struct Permit<'a>(&'a (std::sync::Mutex<usize>, std::sync::Condvar));
        impl Drop for Permit<'_> {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
                self.0.1.notify_one();
            }
        }
        let _permit = Permit(&permits);
        let config = Config {
            seed,
            max_cases: cases,
            max_shrinks: std::env::var("PBT_MAX_SHRINKS")
                .map_or(1000, |s| s.parse().expect("PBT_MAX_SHRINKS is a number")),
            ..Config::default()
        };
        // A specification of its own, whose search and paths no other run shares, searching the same
        // whatever the load of the runs beside it.
        let spec = Spec::parse("loyalty.pbt", LOYALTY).unwrap();
        spec.search_untimed();
        stateful::check(&spec, || loyalty::ports(&spec, bug), &config, 20)
    };
    // Every bug's seeds at once: a test case mostly waits for the imitations to settle.
    let (rows, false_alarms) = std::thread::scope(|s| {
        let rows: Vec<_> = bugs
            .iter()
            .filter(|(name, ..)| only.as_deref().is_none_or(|o| name.ends_with(o)))
            .map(|&(name, bug, minimal_steps, cases)| {
                let run = &run;
                s.spawn(move || {
                    measure_runs(name, minimal_steps, seeds, |seed| run(bug, cases, seed))
                })
            })
            .collect();
        let correct = only.is_none().then(|| {
            let run = &run;
            s.spawn(move || {
                (0..seeds)
                    .filter(|&seed| {
                        !matches!(
                            run(loyalty::Bug::None, 100, seed).result,
                            RunResult::Passed { .. }
                        )
                    })
                    .count()
            })
        });
        (
            rows.into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>(),
            correct.map(|h| h.join().unwrap()),
        )
    });
    println!("{seeds} seeds");
    println!(
        "{:<30} {:>6} {:>7} {:>7} {:>8} {:>8} {:>9}",
        "bug", "found", "median", "p90", "shrinks", "p90", "minimal"
    );
    for row in rows {
        println!(
            "{:<30} {:>6} {:>7} {:>7} {:>8} {:>8} {:>6}/{}",
            row.name,
            row.found.len(),
            percentile(&row.found, 0.5),
            percentile(&row.found, 0.9),
            percentile(&row.shrinks, 0.5),
            percentile(&row.shrinks, 0.9),
            row.minimal,
            row.found.len()
        );
    }
    if let Some(timings) = pbt_runtime::timing::report() {
        print!("{timings}");
    }
    if let Some(n) = false_alarms {
        println!("false alarms: loyalty {n} / {seeds}, 100 cases each");
        assert_eq!(n, 0, "the correct loyalty raised a violation");
    }
}
