//! Runs the attachments specification (ADR 0021) against an in-memory fake of the service that reports
//! the effects each request has: the files it changes and the requests it sends. Every planted bug answers
//! every request correctly, so only the effect lines catch them.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Fake, Handler};
use pbt_dsl::{Call, Spec};
use pbt_runner::{Effect, FileChange, Received};
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};
use serde_json::json;

const ATTACHMENTS: &str = include_str!("../../../corpus/attachments/attachments.pbt");

/// The planted bugs of `corpus/attachments`.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Bug {
    #[default]
    None,
    StrayLog,
    UnescapedKey,
    ReadWrites,
    DeleteKeepsFile,
    PhoneHome,
    MissingNotify,
    NotifyUnchanged,
    NewlineOnDisk,
    WrongEvent,
    WriteBehind,
}

/// write-behind: from a write to its file being written.
const FLUSH_AFTER: Duration = Duration::from_millis(500);

#[derive(Default)]
struct State {
    /// The files the service holds, by absolute path.
    files: BTreeMap<String, String>,
    effects: Vec<Effect>,
    /// write-behind: file changes that happen later, and when.
    later: Vec<(Instant, Effect)>,
    phoned_home: bool,
}

impl State {
    /// The effects that have happened by now.
    fn happened(&mut self) -> &[Effect] {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = self.later.drain(..).partition(|(at, _)| *at <= now);
        self.later = later;
        self.effects.extend(due.into_iter().map(|(_, e)| e));
        &self.effects
    }
}

#[derive(Clone, Default)]
struct Attachments {
    state: Arc<Mutex<State>>,
    bug: Bug,
}

/// The name of a key's file: every character but letters, digits, `_` and `-` percent-encoded.
fn file_name(key: &str) -> String {
    let mut s = String::new();
    for c in key.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            s.push(c);
        } else {
            s.push_str(&format!("%{:02X}", c as u32));
        }
    }
    s + ".blob"
}

/// `/` followed by the segments of `path` with `.` and `..` resolved, as Python's `normpath`.
fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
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

impl Attachments {
    fn file_for(&self, key: &str) -> String {
        if self.bug == Bug::UnescapedKey
            && let Some((dir, _)) = key.rsplit_once('/')
        {
            let dir = normalize(&format!("/data/{dir}"));
            return format!("{}/{}", dir.trim_end_matches('/'), file_name(key));
        }
        format!("/data/{}", file_name(key))
    }

    fn notify(&self, st: &mut State, event: &str, key: &str) {
        let body = json!({"event": event, "key": key}).to_string();
        st.effects.push(Effect::Connection {
            destination: "hooks.test:80".into(),
            received: Received::Http {
                method: "POST".into(),
                path: "/events".into(),
                headers: Vec::new(),
                body: body.into_bytes(),
            },
            at: None,
        });
    }

    fn file(st: &mut State, path: &str, change: FileChange) {
        let contents = st.files.get(path).map(|c| c.clone().into_bytes());
        st.effects.push(Effect::File {
            path: path.into(),
            change,
            contents,
        });
    }
}

impl Handler for Attachments {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut st = self.state.lock().unwrap();
        let Some(raw) = path.strip_prefix("/attachments/") else {
            return (404, String::new());
        };
        let key = decode(raw);
        if key.is_empty()
            || key.chars().count() > 64
            || !key.chars().all(|c| (' '..='~').contains(&c))
        {
            return (400, String::new());
        }
        let file = self.file_for(&key);
        let on_disk = |v: &str| {
            if self.bug == Bug::NewlineOnDisk {
                format!("{v}\n")
            } else {
                v.to_string()
            }
        };
        let read = |st: &State| {
            st.files.get(&file).map(|c| {
                if self.bug == Bug::NewlineOnDisk {
                    c.strip_suffix('\n').unwrap_or(c).to_string()
                } else {
                    c.clone()
                }
            })
        };
        match method {
            "PUT" => {
                if self.bug == Bug::PhoneHome && !st.phoned_home {
                    st.phoned_home = true;
                    st.effects.push(Effect::Connection {
                        destination: "telemetry.example:443".into(),
                        received: Received::Refused,
                        at: None,
                    });
                }
                if self.bug == Bug::StrayLog {
                    let log = "/tmp/attachments.log".to_string();
                    let change = if st.files.contains_key(&log) {
                        FileChange::Changed
                    } else {
                        FileChange::Created
                    };
                    st.files.entry(log.clone()).or_default().push_str("put\n");
                    Attachments::file(&mut st, &log, change);
                }
                let old = read(&st);
                if old.as_deref() == Some(body) {
                    if self.bug == Bug::NotifyUnchanged {
                        self.notify(&mut st, "replaced", &key);
                    }
                    return (200, String::new());
                }
                st.files.insert(file.clone(), on_disk(body));
                let (change, event) = match (&old, self.bug) {
                    (None, Bug::WrongEvent) => (FileChange::Created, "replaced"),
                    (None, _) => (FileChange::Created, "created"),
                    (Some(_), _) => (FileChange::Changed, "replaced"),
                };
                Attachments::file(&mut st, &file, change);
                if self.bug == Bug::WriteBehind {
                    let effect = st.effects.pop().expect("the file's effect");
                    st.later.push((Instant::now() + FLUSH_AFTER, effect));
                }
                self.notify(&mut st, event, &key);
                (if old.is_none() { 201 } else { 200 }, String::new())
            }
            "GET" => match read(&st) {
                Some(v) => {
                    if self.bug == Bug::ReadWrites {
                        Attachments::file(&mut st, &file, FileChange::Changed);
                    }
                    (200, v)
                }
                None => (404, String::new()),
            },
            "DELETE" => {
                let Some(v) = st.files.remove(&file) else {
                    return (404, String::new());
                };
                Attachments::file(&mut st, &file, FileChange::Deleted);
                if self.bug == Bug::DeleteKeepsFile {
                    let kept = format!("{file}.deleted");
                    st.files.insert(kept.clone(), v);
                    Attachments::file(&mut st, &kept, FileChange::Created);
                }
                if self.bug != Bug::MissingNotify {
                    self.notify(&mut st, "deleted", &key);
                }
                (204, String::new())
            }
            _ => (404, String::new()),
        }
    }

    fn effects(&self) -> Option<Vec<Effect>> {
        let mut st = self.state.lock().unwrap();
        st.happened();
        Some(std::mem::take(&mut st.effects))
    }

    fn peek_effects(&self) -> Option<Vec<Effect>> {
        Some(self.state.lock().unwrap().happened().to_vec())
    }
}

fn run(bug: Bug) -> stateful::Report<Call> {
    let spec = Spec::parse("attachments.pbt", ATTACHMENTS).unwrap_or_else(|e| panic!("{e}"));
    let config = Config {
        seed: 0,
        max_cases: 300,
        ..Config::default()
    };
    stateful::check(
        &spec,
        || {
            spec.ports(Box::new(Fake(Attachments {
                bug,
                ..Attachments::default()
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
    let report = run(bug);
    let steps = steps(&report);
    match report.result {
        RunResult::Failed(f) => (f, steps),
        other => panic!("{bug:?} not caught: {other:?}"),
    }
}

#[test]
fn a_correct_service_passes() {
    let report = run(Bug::None);
    assert!(
        matches!(report.result, RunResult::Passed { cases: 300 }),
        "{:?}\n{:?}",
        report.result,
        steps(&report)
    );
}

#[test]
fn every_bug_is_an_effect_violation() {
    for bug in [
        Bug::StrayLog,
        Bug::UnescapedKey,
        Bug::ReadWrites,
        Bug::DeleteKeepsFile,
        Bug::PhoneHome,
        Bug::MissingNotify,
        Bug::NotifyUnchanged,
        Bug::NewlineOnDisk,
        Bug::WrongEvent,
    ] {
        let (f, steps) = failure(bug);
        assert_eq!(f.violation.kind, Kind::Effect, "{bug:?}: {:?}", f.violation);
        println!(
            "{bug:?}: {steps:?}\n  expected {}\n  observed {}",
            f.violation.expected, f.violation.observed
        );
    }
}

#[test]
fn a_file_outside_the_data_directory_is_unaccounted_for() {
    let (f, steps) = failure(Bug::StrayLog);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(f.violation.check, "put");
    assert_eq!(f.violation.expected, "no other effects");
    assert_eq!(
        f.violation.observed,
        r#"file created at "/tmp/attachments.log", contents "put\n""#
    );
}

#[test]
fn a_key_that_escapes_its_segment_is_caught_by_the_path_pattern() {
    let (f, steps) = failure(Bug::UnescapedKey);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(
        f.violation.expected,
        r#"file created at "/data/{any name}", contents """#
    );
    assert!(
        f.violation.observed.starts_with("file created at \"/"),
        "{}",
        f.violation.observed
    );
}

#[test]
fn a_read_that_writes_is_caught() {
    let (f, steps) = failure(Bug::ReadWrites);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(steps[1].starts_with("get "), "{steps:?}");
    assert_eq!(f.violation.expected, "no other effects");
    assert!(f.violation.observed.starts_with("file changed at \"/data/"));
}

#[test]
fn a_delete_that_keeps_the_file_is_caught() {
    let (f, steps) = failure(Bug::DeleteKeepsFile);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(
        f.violation.observed.contains(".blob.deleted"),
        "{}",
        f.violation.observed
    );
}

#[test]
fn a_connection_nobody_expects_is_caught_by_name() {
    let (f, steps) = failure(Bug::PhoneHome);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(
        f.violation.observed,
        r#"connection on "telemetry.example:443", refused"#
    );
}

#[test]
fn a_missing_notification_is_caught() {
    let (f, steps) = failure(Bug::MissingNotify);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(
        f.violation.expected.starts_with(
            r#"http POST "/events" on "hooks.test:80" with body {"event": "deleted", "key": "#
        ),
        "{}",
        f.violation.expected
    );
    assert_eq!(f.violation.observed, "no such effect");
}

#[test]
fn a_notification_for_no_change_is_caught() {
    let (_, steps) = failure(Bug::NotifyUnchanged);
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert_eq!(steps[0], steps[1], "the same put twice");
}

#[test]
fn file_contents_are_checked() {
    let (f, steps) = failure(Bug::NewlineOnDisk);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(
        f.violation.expected,
        r#"file created at "/data/{any name}", contents """#
    );
    assert!(
        f.violation.observed.ends_with(r#"contents "\n""#),
        "{}",
        f.violation.observed
    );
}

#[test]
fn a_request_body_is_checked() {
    let (f, steps) = failure(Bug::WrongEvent);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert!(
        f.violation.expected.contains(r#""event": "created""#),
        "{}",
        f.violation.expected
    );
    assert!(
        f.violation.observed.contains(r#""event":"replaced""#),
        "{}",
        f.violation.observed
    );
}

#[test]
fn a_file_written_too_late_times_out() {
    let (f, steps) = failure(Bug::WriteBehind);
    assert_eq!(steps.len(), 1, "{steps:?}");
    assert_eq!(f.violation.kind, Kind::Timeout);
    assert_eq!(f.violation.check, "put");
    assert_eq!(
        f.violation.expected,
        r#"file created at "/data/{any name}", contents "" within 100ms"#
    );
    assert_eq!(f.violation.observed, "none within 100ms");
}
