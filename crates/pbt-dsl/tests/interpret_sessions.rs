//! Runs the sessions specification (ADR 0020) against an in-memory fake of the service whose clock the
//! interpreter sets before every request: durations and times, `as`, an action without a request, and an
//! invariant that reads `now`.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};
use serde_json::{Value as Json, json};

const SESSIONS: &str = include_str!("../../../corpus/sessions/sessions.pbt");

/// 2030-01-01 00:00:00 UTC, where every test case starts (ADR 0020), in seconds.
const START: i64 = 1_893_456_000;

/// The planted bugs of `corpus/sessions`.
#[derive(Clone, Copy, Default, PartialEq)]
enum Bug {
    #[default]
    None,
    InclusiveExpiry,
    ExpiredRefresh,
    RefreshFromCreation,
    SlidingGet,
}

#[derive(Default)]
struct State {
    /// The clock, in milliseconds since the Unix epoch.
    now_ms: i64,
    /// Each token's lifetime, creation time and expiry, in seconds.
    sessions: BTreeMap<String, (i64, i64, i64)>,
    issued: u64,
}

#[derive(Clone, Default)]
struct Sessions {
    state: Arc<Mutex<State>>,
    bug: Bug,
}

fn error(status: u16, code: &str) -> (u16, String) {
    (status, json!({ "error": code }).to_string())
}

impl Handler for Sessions {
    fn set_clock(&self, unix_ms: i64) {
        self.state.lock().unwrap().now_ms = unix_ms;
    }

    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut st = self.state.lock().unwrap();
        let now = st.now_ms.div_euclid(1000);
        let expired = |e: i64| {
            if self.bug == Bug::InclusiveExpiry {
                now > e
            } else {
                now >= e
            }
        };
        if path == "/sessions" && method == "POST" {
            let ttl = match serde_json::from_str::<Json>(body)
                .ok()
                .and_then(|b| b["ttl"].as_i64())
            {
                Some(n) => n,
                None => return error(400, "invalid_request"),
            };
            if !(1..=86400).contains(&ttl) {
                return error(400, "invalid_ttl");
            }
            st.issued += 1;
            let token = format!("t{:021}", st.issued);
            st.sessions.insert(token.clone(), (ttl, now, now + ttl));
            return (
                201,
                json!({"token": token, "expires_at": now + ttl}).to_string(),
            );
        }
        let rest = path.strip_prefix("/sessions/").expect("a session path");
        let (token, refresh) = match rest.strip_suffix("/refresh") {
            Some(t) => (t.to_string(), true),
            None => (rest.to_string(), false),
        };
        let Some(&(ttl, created, expires)) = st.sessions.get(&token) else {
            return error(404, "not_found");
        };
        match (method, refresh) {
            ("GET", false) => {
                if expired(expires) {
                    return error(401, "expired");
                }
                let mut e = expires;
                if self.bug == Bug::SlidingGet {
                    e = now + ttl;
                    st.sessions.insert(token, (ttl, created, e));
                }
                (200, json!({ "expires_at": e }).to_string())
            }
            ("POST", true) => {
                if self.bug != Bug::ExpiredRefresh && expired(expires) {
                    return error(401, "expired");
                }
                let e = if self.bug == Bug::RefreshFromCreation {
                    created + ttl
                } else {
                    now + ttl
                };
                st.sessions.insert(token, (ttl, created, e));
                (200, json!({ "expires_at": e }).to_string())
            }
            ("DELETE", false) => {
                st.sessions.remove(&token);
                (204, String::new())
            }
            _ => error(404, "not_found"),
        }
    }
}

fn run(src: &str, bug: Bug) -> stateful::Report<Call> {
    let spec = Spec::parse("sessions.pbt", src).unwrap_or_else(|e| panic!("{e}"));
    let config = Config {
        seed: 0,
        max_cases: 300,
        ..Config::default()
    };
    stateful::check(
        &spec,
        || {
            spec.ports(Box::new(Fake(Sessions {
                bug,
                ..Sessions::default()
            })))
        },
        &config,
        20,
    )
}

/// Each step as its action and arguments; tokens, which the service chooses, as `token`.
fn steps(report: &stateful::Report<Call>) -> Vec<String> {
    report
        .steps
        .iter()
        .map(|c| {
            let args: Vec<String> = c
                .args
                .iter()
                .map(|(name, v)| {
                    if name == "token" {
                        "token".into()
                    } else {
                        v.to_string()
                    }
                })
                .collect();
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
    let report = run(SESSIONS, Bug::None);
    assert!(
        matches!(report.result, RunResult::Passed { cases: 300 }),
        "{:?}\n{:?}",
        report.result,
        steps(&report)
    );
}

#[test]
fn a_session_still_valid_at_its_expiry_is_caught() {
    let (f, steps) = failure(SESSIONS, Bug::InclusiveExpiry);
    assert_eq!(f.violation.kind, Kind::Response);
    // `get` and `refresh` share the expiry check, so either shows the bug in three steps.
    assert_eq!(steps[..2], ["create 1s", "timestep 1s"]);
    assert!(
        ["get token", "refresh token"].contains(&steps[2].as_str()),
        "{steps:?}"
    );
    assert_eq!(
        f.violation.expected,
        r#"status 401, body {"error": "expired"}"#
    );
    assert!(
        f.violation
            .observed
            .starts_with("status 200, body {\"expires_at\":"),
        "{}",
        f.violation.observed
    );
}

#[test]
fn a_refresh_that_revives_an_expired_session_is_caught() {
    let (f, steps) = failure(SESSIONS, Bug::ExpiredRefresh);
    assert_eq!(f.violation.kind, Kind::Response);
    assert_eq!(steps, ["create 1s", "timestep 1s", "refresh token"]);
}

#[test]
fn a_refresh_from_the_creation_time_is_caught() {
    let (f, steps) = failure(SESSIONS, Bug::RefreshFromCreation);
    assert_eq!(f.violation.kind, Kind::Response);
    assert_eq!(steps, ["create 2s", "timestep 1s", "refresh token"]);
    assert_eq!(
        f.violation.expected,
        format!(r#"status 200, body {{"expires_at": {}}}"#, START + 3)
    );
}

#[test]
fn a_read_that_extends_a_session_is_caught() {
    let (f, steps) = failure(SESSIONS, Bug::SlidingGet);
    assert_eq!(f.violation.kind, Kind::Response);
    assert_eq!(steps, ["create 2s", "timestep 1s", "get token"]);
}

#[test]
fn a_refresh_that_extends_from_the_old_expiry_breaks_the_invariant() {
    let line = "    afterwards expiry[token] becomes now + lifetime[token]\n";
    assert!(SESSIONS.contains(line));
    let wrong = SESSIONS.replacen(
        line,
        "    afterwards expiry[token] becomes expiry[token] + lifetime[token]\n",
        1,
    );
    let (f, steps) = failure(&wrong, Bug::None);
    assert_eq!(f.violation.kind, Kind::Invariant);
    assert_eq!(f.violation.check, "within_lifetime");
    assert_eq!(steps, ["create 1s", "refresh token"]);
    assert_eq!(
        f.violation.observed,
        r#"after `refresh`, expiry is {"t000000000000000000001": 2030-01-01T00:00:02Z}, now is 2030-01-01T00:00:00Z, lifetime is {"t000000000000000000001": 1s}"#
    );
}

#[test]
fn now_stays_a_whole_number_of_seconds() {
    let line = "random delays = duration between 1s and 28h or earlier ttls";
    assert!(SESSIONS.contains(line));
    let wrong = SESSIONS.replacen(line, "random delays = duration between 1500ms and 2s", 1);
    let (f, _) = failure(&wrong, Bug::None);
    assert_eq!(f.violation.kind, Kind::Specification);
    assert_eq!(
        f.violation.observed,
        "`now` is a whole number of seconds, but would become 2030-01-01T00:00:01.500Z"
    );
}
