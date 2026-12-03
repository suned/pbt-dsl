//! Assertions shared by the corpus acceptance tests. Each entry is specified by `corpus/<entry>/<entry>.pbt`,
//! and its service is set up by the same code as `pbt run` (`pbt::sut_factory`), in a VM or as host
//! processes. The variant is selected by appending `--variant <name>` to the specification's command.

use std::path::{Path, PathBuf};
use std::time::Instant;

use pbt::RunOptions;
use pbt_corpus::expected::{Manifest, Step, entry_dir};
use pbt_corpus::shape::{Size, same_shape};
use pbt_dsl::{Call, Spec, Value};
use pbt_runtime::stateful::{self, Report};
use pbt_runtime::{Config, Failure, RunResult};

pub const MAX_STEPS: usize = 20;

/// The open questions a ratchet names (ADR 0066).
#[allow(dead_code)]
pub const THRESHOLD: &str = "Shrinking a threshold over a sum";
#[allow(dead_code)]
pub const ROUTED: &str = "Shrinking routed deliveries";
#[allow(dead_code)]
pub const NOISY_TIME: &str = "How noisy time is in a VM";

/// A corpus entry, and how its test cases are written in its `expected.json`.
pub struct Entry {
    pub name: &'static str,
    /// The arguments that name something the service created, compared only by which are equal.
    pub references: &'static [&'static str],
    /// A call of the specification, as a step of `expected.json`.
    pub to_step: fn(&Call) -> Step,
}

#[allow(dead_code)]
pub const KV_STORE: Entry = Entry {
    name: "kv-store",
    references: &[],
    to_step: |call| step(&call.action, call, &[("key", "key"), ("value", "value")]),
};

/// accounts: `deposit_nothing` is a deposit, and accounts are references.
#[allow(dead_code)]
pub const ACCOUNTS: Entry = Entry {
    name: "accounts",
    references: &["account", "id", "from", "to"],
    to_step: |call| {
        let op = match call.action.as_str() {
            "deposit_nothing" => "deposit",
            other => other,
        };
        step(
            op,
            call,
            &[
                ("id", "account"),
                ("source", "from"),
                ("target", "to"),
                ("amount", "amount"),
            ],
        )
    },
};

/// sessions: `create_invalid` is a create, durations are whole seconds, and sessions are references.
#[allow(dead_code)]
pub const SESSIONS: Entry = Entry {
    name: "sessions",
    references: &["session"],
    to_step: |call| {
        let op = match call.action.as_str() {
            "create_invalid" => "create",
            other => other,
        };
        step(
            op,
            call,
            &[("ttl", "ttl"), ("delay", "seconds"), ("token", "session")],
        )
    },
};

/// attachments: `put_long` is a put.
#[allow(dead_code)]
pub const ATTACHMENTS: Entry = Entry {
    name: "attachments",
    references: &[],
    to_step: |call| {
        let op = match call.action.as_str() {
            "put_long" => "put",
            other => other,
        };
        step(op, call, &[("key", "key"), ("value", "value")])
    },
};

/// orders: a create's order is its `body`, and orders are references.
#[allow(dead_code)]
pub const ORDERS: Entry = Entry {
    name: "orders",
    references: &["order"],
    to_step: |call| step(&call.action, call, &[("order", "body"), ("id", "order")]),
};

/// canvases: the arguments as `expected.json` names them.
#[allow(dead_code)]
pub const CANVASES: Entry = Entry {
    name: "canvases",
    references: &[],
    to_step: |call| {
        step(
            &call.action,
            call,
            &[
                ("name", "name"),
                ("w", "width"),
                ("h", "height"),
                ("x", "x"),
                ("y", "y"),
                ("c", "colour"),
            ],
        )
    },
};

/// projects: `anonymous` is `me` without a viewer, an `_invalid` action is the action it refuses, and
/// projects and tasks are references.
#[allow(dead_code)]
pub const PROJECTS: Entry = Entry {
    name: "projects",
    references: &["project", "task", "a", "b"],
    to_step: |call| {
        let names: &[(&str, &str)] = &[
            ("viewer", "viewer"),
            ("email", "email"),
            ("name", "name"),
            ("project", "project"),
            ("title", "title"),
            ("assignee", "assignee"),
            ("task", "task"),
            ("a", "a"),
            ("b", "b"),
        ];
        if call.action == "anonymous" {
            let mut s = step("me", call, names);
            s.args.insert("viewer".into(), serde_json::Value::Null);
            return s;
        }
        step(call.action.trim_end_matches("_invalid"), call, names)
    },
};

/// rooms: rooms, messages and subscriptions are references.
#[allow(dead_code)]
pub const ROOMS: Entry = Entry {
    name: "rooms",
    references: &["room", "message", "subscription"],
    to_step: |call| {
        step(
            &call.action,
            call,
            &[
                ("viewer", "viewer"),
                ("name", "name"),
                ("room", "room"),
                ("message", "message"),
                ("body", "text"),
                ("s", "subscription"),
            ],
        )
    },
};

/// fulfilment: a stock change is `stock`, a message another service sends is a `send`, and a delivery is a
/// `deliver` of the messages it hands over (ADR 0038), which are references.
#[allow(dead_code)]
pub const FULFILMENT: Entry = Entry {
    name: "fulfilment",
    references: &["messages"],
    to_step: |call| match call.action.as_str() {
        "set_stock" | "set_invalid_stock" => {
            step("stock", call, &[("sku", "sku"), ("quantity", "quantity")])
        }
        "get_order" => step("get_order", call, &[("id", "order")]),
        "place" => step("send", call, &[("placement", "body")]),
        "cancel" => step("send", call, &[("cancellation", "body")]),
        "send_invalid" => step("send", call, &[("body", "body")]),
        "send_text" => step("send", call, &[("body", "text")]),
        "placement" | "cancellation" | "invalid_message" => {
            let delivered = std::iter::once(call)
                .chain(call.delivery.iter().flat_map(|d| &d.more))
                .map(|c| serde_json::json!({"id": c.args[0].1.to_string()}))
                .collect();
            Step {
                op: "deliver".into(),
                args: [("messages".to_string(), serde_json::Value::Array(delivered))]
                    .into_iter()
                    .collect(),
            }
        }
        other => step(other, call, &[("sku", "sku")]),
    },
};

/// shop: each action as `expected.json` names the request, and orders, whose ids checkout chooses, are
/// references.
/// deposits: a webhook is one the provider owes, or a forged one; `create_invalid` is a create.
#[allow(dead_code)]
pub const DEPOSITS: Entry = Entry {
    name: "deposits",
    references: &["id"],
    to_step: |call| {
        if call.owed.is_some() {
            return step("webhook", call, &[]);
        }
        let op = match call.action.as_str() {
            "create_invalid" => "create",
            "forged" => "webhook",
            other => other,
        };
        step(op, call, &[("amount", "amount"), ("id", "id")])
    },
};

#[allow(dead_code)]
pub const SHOP: Entry = Entry {
    name: "shop",
    references: &["order"],
    to_step: |call| {
        let names: &[(&str, &str)] = &[
            ("sku", "sku"),
            ("quantity", "quantity"),
            ("price", "price"),
            ("account", "account"),
            ("balance", "balance"),
            ("id", "order"),
        ];
        let op = match call.action.as_str() {
            "set_stock" => "stock",
            "set_balance" => "account",
            "get_balance" => "get_account",
            "place" => "order",
            other => other,
        };
        step(op, call, names)
    },
};

/// notes: each action as `expected.json` names it, with a note's text as `text`; a request without a user is
/// a `list` with `null` for one (ADR 0045).
#[allow(dead_code)]
pub const NOTES: Entry = Entry {
    name: "notes",
    references: &[],
    to_step: |call| {
        let names: &[(&str, &str)] = &[
            ("user", "user"),
            ("id", "id"),
            ("content", "text"),
            ("batch", "notes"),
        ];
        match call.action.as_str() {
            "anonymous" => Step {
                op: "list".into(),
                args: [("user".to_string(), serde_json::Value::Null)]
                    .into_iter()
                    .collect(),
            },
            other => step(other, call, names),
        }
    },
};

/// referrals: a message sent is a `send` with its body, or its text when it is not JSON; a delivery is a
/// `deliver` of the messages delivered together, with `cold_start` when the function got a new execution
/// environment first (ADR 0043); messages are references.
#[allow(dead_code)]
pub const REFERRALS: Entry = Entry {
    name: "referrals",
    references: &["id", "messages"],
    to_step: |call| {
        let arg = |name: &str| {
            call.arg(name)
                .map_or(serde_json::Value::Null, Value::to_json)
        };
        let send = |field: &str, value: serde_json::Value| Step {
            op: "send".into(),
            args: [(field.to_string(), value)].into_iter().collect(),
        };
        match call.action.as_str() {
            "sign_up" => send(
                "body",
                serde_json::json!({"type": "signed_up", "user": arg("user"), "ref": arg("ref")}),
            ),
            "fill_order" => send(
                "body",
                serde_json::json!({"type": "order_filled", "user": arg("user")}),
            ),
            "send_invalid" => send("body", arg("body")),
            "send_text" => send("text", arg("body")),
            "signup" | "order_filled" | "invalid_message" => {
                let messages = std::iter::once(call)
                    .chain(call.delivery.iter().flat_map(|d| &d.more))
                    .map(|c| serde_json::Value::from(c.args[0].1.to_string()))
                    .collect();
                let mut args = std::collections::BTreeMap::from([(
                    "messages".to_string(),
                    serde_json::Value::Array(messages),
                )]);
                if call
                    .delivery
                    .as_ref()
                    .is_some_and(|d| d.departures.contains(&pbt_dsl::NEW_ENVIRONMENT))
                {
                    args.insert("cold_start".into(), serde_json::Value::Bool(true));
                }
                Step {
                    op: "deliver".into(),
                    args,
                }
            }
            other => step(other, call, &[("user", "user"), ("viewer", "viewer")]),
        }
    },
};

/// loyalty: the carrier's events and the deliveries of every event are named by their handles, which are
/// references (ADR 0047).
#[allow(dead_code)]
pub const LOYALTY: Entry = Entry {
    name: "loyalty",
    references: &["id", "messages", "event"],
    to_step: |call| {
        let handle = |c: &Call| serde_json::Value::from(c.args[0].1.to_string());
        match call.action.as_str() {
            "place" => step(
                "place",
                call,
                &[
                    ("id", "id"),
                    ("customer", "customer"),
                    ("total", "total"),
                    ("parcels", "parcels"),
                ],
            ),
            "get_order" => step("get_order", call, &[("id", "id")]),
            "refund" => step("refund", call, &[("o", "id")]),
            "carrier_delivers" => {
                let parcel = call
                    .arg("parcel")
                    .map_or(serde_json::Value::Null, Value::to_json);
                Step {
                    op: "put".into(),
                    args: [
                        ("id".to_string(), serde_json::Value::from("c")),
                        ("order".to_string(), parcel["order"].clone()),
                        ("parcel".to_string(), parcel["parcel"].clone()),
                    ]
                    .into_iter()
                    .collect(),
                }
            }
            "parcel_arrives" => {
                let messages = std::iter::once(call)
                    .chain(call.delivery.iter().flat_map(|d| &d.more))
                    .map(handle)
                    .collect();
                Step {
                    op: "inbox".into(),
                    args: [("messages".to_string(), serde_json::Value::Array(messages))]
                        .into_iter()
                        .collect(),
                }
            }
            "award" | "revoke" => Step {
                op: "invoke".into(),
                args: [("event".to_string(), handle(call))].into_iter().collect(),
            },
            "timestep" => step("advance", call, &[("delay", "seconds")]),
            "get_award" => step("get_award", call, &[("o", "order")]),
            other => step(other, call, &[("customer", "customer")]),
        }
    },
};

/// A step with operation `op`, and the call's arguments renamed as `names` says.
/// notices: tokens, subscriptions and messages are references; a forged token's defect and a `leave` with
/// no `$disconnect` are the step's departures.
#[allow(dead_code)]
pub const NOTICES: Entry = Entry {
    name: "notices",
    references: &["token", "subscription", "messages"],
    to_step: |call| {
        let names: &[(&str, &str)] = &[
            ("name", "user"),
            ("verified", "verified"),
            ("token", "token"),
            ("topic", "topic"),
            ("body", "text"),
            ("s", "subscription"),
        ];
        match call.action.as_str() {
            "forge" => {
                let mut s = step("forge", call, names);
                let defect = call
                    .departures
                    .iter()
                    .find_map(|d| d.strip_prefix("forged: "))
                    .unwrap_or_default();
                s.args.insert("defect".into(), defect.into());
                s
            }
            "leave" => {
                let mut s = step("leave", call, names);
                let left_out = call
                    .departures
                    .contains(&pbt_imitation::DISCONNECT_DEPARTURE);
                s.args.insert("disconnect".into(), (!left_out).into());
                s
            }
            "send_invalid" => {
                let mut s = step("send_invalid", call, &[("token", "token")]);
                s.args.insert(
                    "body".into(),
                    call.arg("body")
                        .map_or(serde_json::Value::Null, Value::to_json),
                );
                s
            }
            "publish" => {
                let messages = std::iter::once(call)
                    .chain(call.delivery.iter().flat_map(|d| &d.more))
                    .map(|c| serde_json::Value::from(c.args[0].1.to_string()))
                    .collect();
                Step {
                    op: "deliver".into(),
                    args: [("messages".to_string(), serde_json::Value::Array(messages))]
                        .into_iter()
                        .collect(),
                }
            }
            other => step(other, call, names),
        }
    },
};

fn step(op: &str, call: &Call, names: &[(&str, &str)]) -> Step {
    let args = names
        .iter()
        .filter_map(|(from, to)| {
            let json = match call.arg(from)? {
                Value::Text(s) => serde_json::Value::from(s.clone()),
                Value::Num(n) => serde_json::Value::from(*n),
                Value::Duration(ms) => serde_json::Value::from(ms / 1000),
                // A subscription is shown as reports show it, `subscription#0` (ADR 0034).
                h @ Value::Handle(..) => serde_json::Value::from(h.to_string()),
                other => other.to_json(),
            };
            Some((to.to_string(), json))
        })
        .collect();
    Step {
        op: op.into(),
        args,
    }
}

/// How the service runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// As host processes, with free ports so that tests can run in parallel.
    Process,
    /// In VMs, each test case restored from a saved state. Only the `*_vm` tests use it.
    #[allow(dead_code)]
    Vm,
}

pub fn env_or(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[allow(dead_code)]
pub fn spec(dir: &Path, entry: &Entry) -> Spec {
    Spec::load(&dir.join(format!("{}.pbt", entry.name))).unwrap_or_else(|e| panic!("{e}"))
}

/// The entry's directory as the services run from it. An entry with Go programs is built for the host into
/// its `bin/`; in a VM, they run from a copy of the entry built for Linux, since one directory cannot hold
/// both builds (ADR 0044).
#[allow(dead_code)]
pub fn dir(entry: &Entry, mode: Mode) -> PathBuf {
    let dir = entry_dir(entry.name);
    if mode == Mode::Vm && dir.join("go.mod").exists() {
        linux_build(&dir, entry.name)
    } else {
        dir
    }
}

/// A copy of the entry in `dir`, without its host build, with its Go programs built for the guest into
/// `bin/`. Built once for each test process.
fn linux_build(dir: &Path, name: &str) -> PathBuf {
    static BUILT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let copy = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/pbt-linux")
        .join(name);
    let mut built = BUILT.lock().expect("built entries");
    if built.iter().any(|b| b == name) {
        return copy;
    }
    let _ = std::fs::remove_dir_all(&copy);
    copy_dir(dir, &copy).unwrap_or_else(|e| panic!("copy {}: {e}", dir.display()));
    let status = std::process::Command::new("go")
        .args(["build", "-o", "bin/", "./..."])
        .current_dir(&copy)
        .env("GOOS", "linux")
        .env(
            "GOARCH",
            if cfg!(target_arch = "x86_64") {
                "amd64"
            } else {
                "arm64"
            },
        )
        .env("CGO_ENABLED", "0")
        .status()
        .unwrap_or_else(|e| panic!("go build for Linux: {e}"));
    assert!(
        status.success(),
        "go build for Linux failed in {}",
        copy.display()
    );
    built.push(name.to_string());
    copy
}

/// Copies a directory's files, leaving out its `bin/`.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name() == "bin" {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn run(entry: &Entry, mode: Mode, variant: &str, seed: u64, max_cases: usize) -> Report<Call> {
    let dir = dir(entry, mode);
    let spec = spec(&dir, entry);
    let options = RunOptions {
        no_isolation: mode == Mode::Process,
        free_ports: mode == Mode::Process,
        extra_args: vec!["--variant".into(), variant.into()],
        cache: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pbt-cache")),
        ..RunOptions::default()
    };
    let (factory, _) = pbt::sut_factory(&spec, &dir, &options)
        .unwrap_or_else(|e| panic!("[{variant}] set up: {e:?}"));
    let config = Config {
        seed,
        max_cases,
        ..Config::default()
    };
    let started = Instant::now();
    let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        stateful::check(&spec, factory, &config, MAX_STEPS)
    }))
    .unwrap_or_else(|payload| match payload.downcast::<pbt::SetupFailure>() {
        Ok(f) => panic!(
            "[{variant}] a test case's service could not be set up: {}",
            f.0
        ),
        Err(payload) => std::panic::resume_unwind(payload),
    });
    if let Some(timings) = pbt_runtime::timing::report() {
        eprint!("[{variant}] seed {seed}: {timings}");
        pbt_runtime::timing::reset();
    }
    let ran = match &report.result {
        RunResult::Passed { cases } => *cases,
        RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. } => {
            f.cases_to_detect + f.shrink_attempts
        }
    };
    println!(
        "[{variant}] {ran} test cases in {:?}, {:?} per test case",
        started.elapsed(),
        started.elapsed() / ran.max(1) as u32
    );
    report
}

/// Runs `variant` with seeds 0 to `seeds`, `cases` test cases of `steps` steps each and no shrinking,
/// with its request times
/// recorded under the label `<entry>/<variant>`. Needs `PBT_REQUEST_TIMES`, under which time bounds are not
/// enforced; a test case that fails for another reason ends its seed's run.
#[allow(dead_code)]
pub fn record_times(
    entry: &Entry,
    mode: Mode,
    variant: &str,
    seeds: usize,
    cases: usize,
    steps: usize,
) {
    assert!(
        pbt_runtime::request_times::enabled(),
        "set PBT_REQUEST_TIMES to the file to record to"
    );
    pbt_runtime::request_times::set_label(&format!("{}/{variant}", entry.name));
    for seed in 0..seeds as u64 {
        let dir = dir(entry, mode);
        let spec = spec(&dir, entry);
        let options = RunOptions {
            no_isolation: mode == Mode::Process,
            free_ports: mode == Mode::Process,
            extra_args: vec!["--variant".into(), variant.into()],
            cache: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pbt-cache")),
            ..RunOptions::default()
        };
        let (factory, _) = pbt::sut_factory(&spec, &dir, &options)
            .unwrap_or_else(|e| panic!("[{variant}] set up: {e:?}"));
        let config = Config {
            seed,
            max_cases: cases,
            max_shrinks: 0,
            confirmations: 0,
        };
        let started = Instant::now();
        let report = stateful::check_lengths(&spec, factory, &config, steps, steps);
        let outcome = match &report.result {
            RunResult::Passed { cases } => format!("{cases} cases"),
            RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. } => format!(
                "stopped after {} cases: {:?} {}",
                f.cases_to_detect, f.violation.kind, f.violation.observed
            ),
        };
        println!(
            "[{}/{variant}] seed {seed}: {outcome} in {:.1?}",
            entry.name,
            started.elapsed()
        );
    }
}

/// The `at_most` of the first `elapsed_ms` in a manifest's expected outcome.
fn time_bound(failure: &serde_json::Value) -> Option<i64> {
    fn find(v: &serde_json::Value) -> Option<i64> {
        match v {
            serde_json::Value::Object(o) => o
                .get("elapsed_ms")
                .and_then(|e| e["at_most"].as_i64())
                .or_else(|| o.values().find_map(find)),
            serde_json::Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    find(&failure["expected"])
}

pub fn render(steps: &[Step]) -> String {
    steps
        .iter()
        .map(|s| {
            let mut out = s.op.clone();
            for (name, value) in &s.args {
                out.push_str(&format!(" {name}={value}"));
            }
            out
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Checks that `variant` raises no violation, over `PBT_SEEDS` runs (default `seeds`) of `PBT_CASES` test
/// cases (default `cases`).
#[allow(dead_code)]
pub fn assert_no_violation(entry: &Entry, mode: Mode, variant: &str, seeds: usize, cases: usize) {
    let cases = env_or("PBT_CASES", cases);
    for seed in 0..env_or("PBT_SEEDS", seeds) as u64 {
        let report = run(entry, mode, variant, seed, cases);
        let steps: Vec<Step> = report.steps.iter().map(entry.to_step).collect();
        match report.result {
            RunResult::Passed { cases } => {
                println!("[{variant}] seed {seed}: {cases} cases, no violation")
            }
            other => panic!(
                "[{variant}] false alarm with seed {seed}: {other:?}\n  steps: {}",
                render(&steps)
            ),
        }
    }
}

/// What a shrunk case is compared with (ADR 0066), in the order of [`Size`]: steps first.
enum Judge {
    /// No larger than the known minimal case.
    Minimal,
    /// No larger than the size a known stall reaches, the stall explained by an open question.
    Ratchet(Size, &'static str),
    /// Not compared: the bug is found first by another of its symptoms.
    Unjudged,
}

/// Checks that `variant`'s bug is caught within `PBT_CASES` test cases (default `cases`), with the
/// expected kind, and shrunk to no larger than the known minimal case.
#[allow(dead_code)]
pub fn assert_caught(entry: &Entry, mode: Mode, variant: &str, cases: usize) {
    caught(entry, mode, variant, cases, 0, None, Judge::Minimal);
}

/// As `assert_caught`, for a bug the shrinker is known to stop short for, for the reason the open question
/// `question` gives: the shrunk case is compared with `ratchet`, the size it reached when the test was last
/// changed, rather than with the known minimal case. A smaller case is reported, so that the ratchet can be
/// lowered; it is never raised.
#[allow(dead_code)]
pub fn assert_caught_within(
    entry: &Entry,
    mode: Mode,
    variant: &str,
    cases: usize,
    ratchet: Size,
    question: &'static str,
) {
    caught(
        entry,
        mode,
        variant,
        cases,
        0,
        None,
        Judge::Ratchet(ratchet, question),
    );
}

/// As `assert_caught`, for a bug found first by another of its symptoms, of kind `kind`. Shrinking keeps
/// only cases that fail the same check (ADR 0008), so the case is not compared with the known minimal one.
#[allow(dead_code)]
pub fn assert_caught_as(entry: &Entry, mode: Mode, variant: &str, cases: usize, kind: &str) {
    caught(entry, mode, variant, cases, 0, Some(kind), Judge::Unjudged);
}

/// As `assert_caught`, with seed `seed` rather than 0, for a bug that seed 0 does not find within a budget
/// a test can afford.
#[allow(dead_code)]
pub fn assert_caught_with_seed(entry: &Entry, mode: Mode, variant: &str, cases: usize, seed: u64) {
    caught(entry, mode, variant, cases, seed, None, Judge::Minimal);
}

fn caught(
    entry: &Entry,
    mode: Mode,
    variant: &str,
    cases: usize,
    seed: u64,
    kind: Option<&str>,
    judge: Judge,
) {
    let manifest = Manifest::load(&entry_dir(entry.name));
    let expected = &manifest.variants[variant];
    let kind = kind.unwrap_or_else(|| {
        expected
            .violation
            .as_deref()
            .expect("a bug variant has a violation kind")
    });
    let minimal = &expected.minimal_case;
    let cases = env_or("PBT_CASES", cases);

    if let Ok(seeds) = std::env::var("PBT_MEASURE_SEEDS") {
        let seeds = seeds.parse().expect("PBT_MEASURE_SEEDS is a number");
        return measure(entry, mode, variant, cases, seeds, kind, &judge, minimal);
    }

    let report = run(entry, mode, variant, seed, cases);
    let steps: Vec<Step> = report.steps.iter().map(entry.to_step).collect();
    let failure = match report.result {
        RunResult::Failed(f) => f,
        other => panic!("[{variant}] bug not caught: {other:?}"),
    };

    let (size, minimal_size) = (
        Size::of(&steps, entry.references),
        Size::of(minimal, entry.references),
    );
    println!(
        "[{variant}] caught after {} cases, {} shrink attempts{}\n  shrunk:  {}  ({size:?})\n  minimal: {}  ({minimal_size:?})\n  same shape: {}\n  violation: {:?}",
        failure.cases_to_detect,
        failure.shrink_attempts,
        if spent_budget(&failure) {
            ", the budget spent"
        } else {
            ""
        },
        render(&steps),
        render(minimal),
        same_shape(&steps, minimal, entry.references),
        failure.violation,
    );

    assert_eq!(
        failure.violation.kind.as_str(),
        kind,
        "[{variant}] wrong kind: {:?}",
        failure.violation
    );
    // A time bound is reported with the bound the manifest records (ADR 0030).
    if let Some(at_most) = expected.failure.as_ref().and_then(time_bound) {
        let bound = format!(" within {}", Value::Duration(at_most));
        assert!(
            failure.violation.expected.ends_with(&bound),
            "[{variant}] expected a bound of {at_most} ms: {:?}",
            failure.violation
        );
    }
    match judge {
        Judge::Minimal => assert!(
            size <= minimal_size,
            "[{variant}] shrunk case {size:?} is larger than the known minimal case {minimal_size:?}"
        ),
        Judge::Ratchet(ratchet, question) => {
            assert!(
                size <= ratchet,
                "[{variant}] shrunk case {size:?} is larger than its ratchet {ratchet:?} (open question \"{question}\")"
            );
            if size <= minimal_size {
                println!(
                    "[{variant}] shrunk to no larger than the known minimal case: `assert_caught` would pass"
                );
            } else if size < ratchet {
                println!("[{variant}] shrunk below its ratchet: lower it to {size:?}");
            }
        }
        Judge::Unjudged => {}
    }
}

/// Whether shrinking stopped because it ran out of runs rather than at a case no pass could shrink.
fn spent_budget(failure: &Failure) -> bool {
    failure.shrink_attempts >= Config::default().max_shrinks
}

/// Runs `variant` with seeds 0 to `seeds` and prints one row of how it shrank, without judging it
/// (ADR 0066): with how many seeds it was caught with the expected kind; of those, how many shrank to no
/// larger than the known minimal case, and than the ratchet if it has one; how many distinct sizes they
/// shrank to; the median and largest number of shrink runs; and how many spent the budget.
#[allow(clippy::too_many_arguments)]
fn measure(
    entry: &Entry,
    mode: Mode,
    variant: &str,
    cases: usize,
    seeds: u64,
    kind: &str,
    judge: &Judge,
    minimal: &[Step],
) {
    let minimal_size = Size::of(minimal, entry.references);
    let mut sizes = Vec::new();
    let mut runs = Vec::new();
    let mut spent = 0;
    for seed in 0..seeds {
        let report = run(entry, mode, variant, seed, cases);
        let steps: Vec<Step> = report.steps.iter().map(entry.to_step).collect();
        let failure = match report.result {
            RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. } => f,
            RunResult::Passed { .. } => continue,
        };
        if failure.violation.kind.as_str() != kind {
            continue;
        }
        sizes.push(Size::of(&steps, entry.references));
        runs.push(failure.shrink_attempts);
        spent += usize::from(spent_budget(&failure));
    }
    let count = |limit: Size| sizes.iter().filter(|&&s| s <= limit).count();
    let caught = sizes.len();
    let judged = match judge {
        Judge::Minimal => format!("minimal {}/{caught}", count(minimal_size)),
        Judge::Ratchet(ratchet, _) => format!(
            "minimal {}/{caught}, within ratchet {}/{caught}",
            count(minimal_size),
            count(*ratchet)
        ),
        Judge::Unjudged => "not compared".into(),
    };
    let mut distinct = sizes.clone();
    distinct.sort();
    distinct.dedup();
    runs.sort();
    println!(
        "shrinking {}/{variant} {mode:?}: caught {caught}/{seeds}, {judged}, {} distinct sizes, shrink runs median {} largest {}, budget spent {spent}",
        entry.name,
        distinct.len(),
        runs.get(runs.len() / 2)
            .map_or("-".into(), |r| r.to_string()),
        runs.last().map_or("-".into(), |r| r.to_string()),
    );
}
