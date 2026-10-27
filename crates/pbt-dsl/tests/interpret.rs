//! Runs the kv-store specification against an in-memory fake of the service, with and without a planted
//! bug, to test the interpreter without starting any processes.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use pbt_dsl::Spec;
use pbt_runner::{Stream, Sut};
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

const KV_STORE: &str = include_str!("../../../corpus/kv-store/kv-store.pbt");

/// A fake kv-store. With `stale_overwrite`, a PUT to an existing key keeps the old value.
#[derive(Clone, Default)]
struct Fake {
    store: Arc<Mutex<BTreeMap<String, String>>>,
    stale_overwrite: bool,
}

impl Fake {
    fn respond(&self, method: &str, path: &str, body: String) -> (u16, String) {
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

/// One connection: collects the request, then serves the response.
struct Conn {
    fake: Fake,
    request: Vec<u8>,
    response: Option<io::Cursor<Vec<u8>>>,
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.request.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.response.is_none() {
            let raw = String::from_utf8(self.request.clone()).expect("UTF-8 request");
            let (head, body) = raw.split_once("\r\n\r\n").expect("a complete request");
            let mut words = head.split(' ');
            let (method, path) = (words.next().unwrap(), words.next().unwrap());
            let (status, body) = self.fake.respond(method, path, body.to_string());
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            self.response = Some(io::Cursor::new(response.into_bytes()));
        }
        self.response.as_mut().unwrap().read(buf)
    }
}

impl Sut for Fake {
    fn connect(&self) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(Conn {
            fake: self.clone(),
            request: Vec::new(),
            response: None,
        }))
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
            spec.ports(Box::new(Fake {
                stale_overwrite,
                ..Fake::default()
            }))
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
    assert_eq!(steps, [r#"put "A" """#, r#"put "A" "0""#, r#"get "A""#]);
    assert_eq!(failure.violation.expected, r#"status 200, body "0""#);
    assert_eq!(failure.violation.observed, r#"status 200, body """#);
}
