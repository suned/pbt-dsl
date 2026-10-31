//! Runs the canvases specification (ADR 0024) against an in-memory fake of the service that takes time to
//! answer, reports its events in the background and runs out of memory as the real one would under its
//! `memory_limit`. Every planted bug answers every request correctly, so only the time bounds and the
//! memory limit catch them.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runner::{Effect, Received};
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};
use serde_json::{Value, json};

const CANVASES: &str = include_str!("../../../corpus/canvases/canvases.pbt");

/// The planted bugs of `corpus/canvases`.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Bug {
    #[default]
    None,
    SlowMiss,
    BacktrackingName,
    SlowFill,
    UndoHistory,
    DeleteKeepsPixels,
    BatchedCapture,
    FillCopies,
}

const MAX_SIDE: u64 = 2048;
const CAPACITY: u64 = 2048 * 2048;
/// What the fake may hold beyond its footprint before it is killed. Under the specification's
/// `memory_limit` of 32 MiB, the real service holds 12 MiB once ready, and the page cache it cannot do
/// without leaves it about 17 MiB more (measured in the framework's VM: a trash and a new canvas of
/// 16.7 MiB together pass, and of 18.5 MiB are killed).
const ROOM: u64 = 17 << 20;
/// How long the correct service takes to report an event in the background.
const CAPTURE_TAKES: Duration = Duration::from_millis(3);
/// batched-capture: from a batch's first event to sending the batch.
const FLUSH_AFTER: Duration = Duration::from_millis(250);

struct Canvas {
    width: u64,
    height: u64,
    colour: String,
}

impl Canvas {
    fn bytes(&self) -> u64 {
        3 * self.width * self.height
    }
}

#[derive(Default)]
struct State {
    canvases: BTreeMap<String, Canvas>,
    /// Memory held besides the canvases: delete-keeps-pixels' trash, undo-history's copies.
    kept: u64,
    killed: bool,
    /// Events and when the analytics service receives each.
    events: Vec<(Instant, Effect)>,
    /// batched-capture: when the current batch is sent.
    batch: Option<Instant>,
}

impl State {
    fn held(&self) -> u64 {
        self.kept + self.canvases.values().map(Canvas::bytes).sum::<u64>()
    }

    /// Needs `bytes` more for a moment, and is killed if that is more than the limit leaves room for.
    fn need(&mut self, bytes: u64) -> bool {
        if self.held() + bytes > ROOM {
            self.killed = true;
        }
        !self.killed
    }
}

#[derive(Clone, Default)]
struct Canvases {
    state: Arc<Mutex<State>>,
    bug: Bug,
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

/// Words of lowercase letters and digits separated by single dashes.
fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.split('-').all(|w| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn error(status: u16, code: &str) -> (u16, String, Duration) {
    (status, json!({ "error": code }).to_string(), Duration::ZERO)
}

/// A status that closes the connection without a response, as a killed service does.
const KILLED: (u16, String, Duration) = (0, String::new(), Duration::ZERO);

impl Canvases {
    fn capture(&self, st: &mut State, name: &str) {
        let now = Instant::now();
        let at = if self.bug == Bug::BatchedCapture {
            *st.batch.get_or_insert(now + FLUSH_AFTER)
        } else {
            now + CAPTURE_TAKES
        };
        st.events.push((
            at,
            Effect::Connection {
                destination: "analytics.test:80".into(),
                received: Received::Http {
                    method: "POST".into(),
                    path: "/capture".into(),
                    headers: Vec::new(),
                    body: json!({"event": "canvas_created", "name": name})
                        .to_string()
                        .into_bytes(),
                },
                at: None,
            },
        ));
    }

    fn put(&self, st: &mut State, raw: &str, body: &Value) -> (u16, String, Duration) {
        let name = decode(raw);
        if !valid_name(&name) {
            // backtracking-name: exponential in the length of the word before the character outside the rule.
            let takes = if self.bug == Bug::BacktrackingName {
                Duration::from_nanos(40 << name.len().min(40))
            } else {
                Duration::ZERO
            };
            let (status, body, _) = error(400, "invalid_name");
            return (status, body, takes);
        }
        let side = |f: &str| body[f].as_u64().filter(|n| (1..=MAX_SIDE).contains(n));
        let (Some(w), Some(h)) = (side("width"), side("height")) else {
            return error(400, "invalid_size");
        };
        let pixels: u64 = st.canvases.values().map(|c| c.width * c.height).sum();
        if pixels + w * h > CAPACITY {
            return error(507, "full");
        }
        let created = st.canvases.remove(&name).is_none();
        if !st.need(3 * w * h) {
            return KILLED;
        }
        st.canvases.insert(
            name.clone(),
            Canvas {
                width: w,
                height: h,
                colour: "#ffffff".into(),
            },
        );
        if created {
            self.capture(st, &name);
        }
        let status = if created { 201 } else { 200 };
        (
            status,
            json!({"width": w, "height": h}).to_string(),
            Duration::ZERO,
        )
    }

    fn fill(&self, st: &mut State, raw: &str, body: &Value) -> (u16, String, Duration) {
        let name = decode(raw);
        if !valid_name(&name) {
            return error(400, "invalid_name");
        }
        let Some(bytes) = st.canvases.get(&name).map(Canvas::bytes) else {
            return error(404, "not_found");
        };
        let Some(colour) = body["colour"].as_str() else {
            return error(400, "invalid_colour");
        };
        match self.bug {
            Bug::UndoHistory => {
                if !st.need(bytes) {
                    return KILLED;
                }
                st.kept += bytes;
            }
            Bug::FillCopies if !st.need(bytes) => return KILLED,
            _ => {}
        }
        let takes = if self.bug == Bug::SlowFill {
            Duration::from_nanos(100 * bytes / 3)
        } else {
            Duration::ZERO
        };
        st.canvases.get_mut(&name).unwrap().colour = colour.to_string();
        (204, String::new(), takes)
    }

    fn pixel(&self, st: &State, raw: &str, x: u64, y: u64) -> (u16, String, Duration) {
        let name = decode(raw);
        if !valid_name(&name) {
            return error(400, "invalid_name");
        }
        let Some(c) = st.canvases.get(&name) else {
            let (status, body, _) = error(404, "not_found");
            let takes = if self.bug == Bug::SlowMiss {
                Duration::from_millis(250)
            } else {
                Duration::ZERO
            };
            return (status, body, takes);
        };
        if x >= c.width || y >= c.height {
            return error(404, "not_found");
        }
        (200, json!({"colour": c.colour}).to_string(), Duration::ZERO)
    }

    fn delete(&self, st: &mut State, raw: &str) -> (u16, String, Duration) {
        let name = decode(raw);
        if !valid_name(&name) {
            return error(400, "invalid_name");
        }
        let Some(c) = st.canvases.remove(&name) else {
            return error(404, "not_found");
        };
        if self.bug == Bug::DeleteKeepsPixels {
            st.kept += c.bytes();
        }
        (204, String::new(), Duration::ZERO)
    }

    /// The events the analytics service has received by now.
    fn received(st: &State) -> Vec<Effect> {
        let now = Instant::now();
        st.events
            .iter()
            .filter(|(at, _)| *at <= now)
            .map(|(_, e)| e.clone())
            .collect()
    }
}

impl Handler for Canvases {
    fn respond(&self, _: &str, _: &str, _: &str) -> (u16, String) {
        unreachable!("served by `serve`")
    }

    fn serve(&self, method: &str, path: &str, body: &str) -> (u16, String, Duration) {
        let mut st = self.state.lock().unwrap();
        if st.killed {
            return KILLED;
        }
        let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (method, parts.as_slice()) {
            ("PUT", ["canvases", name]) => self.put(&mut st, name, &body),
            ("DELETE", ["canvases", name]) => self.delete(&mut st, name),
            ("POST", ["canvases", name, "fill"]) => self.fill(&mut st, name, &body),
            ("GET", ["canvases", name, "pixels", x, y]) => {
                self.pixel(&st, name, x.parse().unwrap(), y.parse().unwrap())
            }
            _ => error(404, "not_found"),
        }
    }

    fn out_of_memory(&self) -> bool {
        self.state.lock().unwrap().killed
    }

    fn effects(&self) -> Option<Vec<Effect>> {
        let mut st = self.state.lock().unwrap();
        let effects = Canvases::received(&st);
        let now = Instant::now();
        st.events.retain(|(at, _)| *at > now);
        if st.batch.is_some_and(|b| b <= now) {
            st.batch = None;
        }
        Some(effects)
    }

    fn peek_effects(&self) -> Option<Vec<Effect>> {
        Some(Canvases::received(&self.state.lock().unwrap()))
    }
}

fn run(bug: Bug, cases: usize) -> stateful::Report<Call> {
    let spec = Spec::parse("canvases.pbt", CANVASES).unwrap_or_else(|e| panic!("{e}"));
    let config = Config {
        seed: 0,
        max_cases: cases,
        ..Config::default()
    };
    stateful::check(
        &spec,
        || {
            spec.ports(Box::new(Fake(Canvases {
                bug,
                ..Canvases::default()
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

fn failure(bug: Bug) -> (pbt_runtime::Failure, Vec<String>) {
    let report = run(bug, 300);
    let steps = steps(&report);
    match report.result {
        RunResult::Failed(f) => (f, steps),
        other => panic!("{bug:?} not caught: {other:?}"),
    }
}

#[test]
fn a_correct_service_passes() {
    let report = run(Bug::None, 200);
    assert!(
        matches!(report.result, RunResult::Passed { cases: 200 }),
        "{:?}\n{:?}",
        report.result,
        steps(&report)
    );
}

#[test]
fn a_slow_miss_times_out() {
    let (f, steps) = failure(Bug::SlowMiss);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(f.violation.kind, Kind::Timeout);
    assert_eq!(f.violation.check, "get");
    assert_eq!(f.violation.expected, "a response within 50ms");
    assert_eq!(f.violation.observed, "none within 50ms");
}

#[test]
fn a_backtracking_name_times_out() {
    let (f, steps) = failure(Bug::BacktrackingName);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert!(steps[0].starts_with("put_invalid "), "{steps:?}");
    assert_eq!(f.violation.kind, Kind::Timeout);
    // 2^21 × 40 ns is 84 ms, and 2^20 × 40 ns is 42 ms, which a loaded machine can push past 50 ms.
    let name = steps[0]
        .trim_start_matches("put_invalid ")
        .trim_matches('"');
    assert!((20..=22).contains(&name.len()), "{name}");
}

#[test]
fn a_slow_fill_times_out() {
    let (f, steps) = failure(Bug::SlowFill);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(f.violation.kind, Kind::Timeout);
    assert_eq!(f.violation.check, "fill");
    assert_eq!(f.violation.expected, "a response within 100ms");
}

#[test]
fn a_late_event_times_out() {
    let (f, steps) = failure(Bug::BatchedCapture);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(f.violation.kind, Kind::Timeout);
    assert_eq!(f.violation.check, "put");
    assert!(
        f.violation.expected.starts_with(r#"http POST "/capture" on "analytics.test:80" with body {"event": "canvas_created", "name": "#)
            && f.violation.expected.ends_with(" within 50ms"),
        "{}",
        f.violation.expected
    );
    assert_eq!(f.violation.observed, "none within 50ms");
}

#[test]
fn the_memory_bugs_run_out_of_memory() {
    // delete-keeps-pixels needs 3 actions, but shrinks to 4 here, as in a VM: an extra canvas holds the
    // total over the limit while the others are lowered to just above it, and shrinking never raises a
    // value (docs/open-questions.md, "Shrinking a threshold over a sum").
    for (bug, check, actions) in [
        (Bug::UndoHistory, "fill", 2),
        (Bug::FillCopies, "fill", 2),
        (Bug::DeleteKeepsPixels, "put", 4),
    ] {
        let (f, steps) = failure(bug);
        assert_eq!(
            f.violation.kind,
            Kind::Resource,
            "{bug:?}: {:?}",
            f.violation
        );
        assert_eq!(f.violation.check, check, "{bug:?}");
        assert_eq!(steps.len(), actions, "{bug:?}: {steps:?}");
        assert_eq!(
            f.violation.observed,
            format!(
                "it was killed during `{check}`, needing more than its `memory_limit` of 32MiB"
            )
        );
        println!("{bug:?}: {steps:?}");
    }
}
