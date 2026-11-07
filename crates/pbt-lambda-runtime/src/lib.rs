//! The Lambda Runtime API for one execution environment (ADR 0043): what its program asks for work, and
//! where it posts each invocation's result.
//!
//! The framework serves it on the host for a function run without isolation, and the guest agent serves it
//! inside a function's VM (ADR 0044), so that the program's waiting request is saved with the VM. A new
//! environment on the same listener is a `reset`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

const PREFIX: &str = "/2018-06-01/runtime";

/// What the program posted for an invocation: its response, or its error.
pub type Posted = Result<Vec<u8>, Vec<u8>>;

pub struct Api {
    state: Mutex<State>,
    changed: Condvar,
    addr: SocketAddr,
    arn: String,
}

#[derive(Default)]
struct State {
    /// Which environment the state is of: `reset` starts the next.
    generation: u64,
    /// The program has asked for an invocation at least once.
    ready: bool,
    init_error: Option<Vec<u8>>,
    /// An invocation submitted, and not yet handed to the program.
    pending: Option<Pending>,
    /// The invocation handed to the program, whose result has not been posted.
    current: Option<String>,
    /// The result posted for an invocation, by its id.
    result: Option<(String, Posted)>,
    closed: bool,
}

struct Pending {
    id: String,
    payload: Vec<u8>,
    deadline_ms: i64,
}

/// What the environment's start waits for.
pub struct Readiness {
    pub ready: bool,
    pub init_error: Option<Vec<u8>>,
}

impl Api {
    /// Serves the API on `listener` until `close`.
    pub fn serve(listener: TcpListener, arn: String) -> Arc<Api> {
        let addr = listener.local_addr().expect("a bound listener");
        let api = Arc::new(Api {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            addr,
            arn,
        });
        let serving = Arc::clone(&api);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if serving.lock().closed {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let api = Arc::clone(&serving);
                thread::spawn(move || api.handle(stream));
            }
        });
        api
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("runtime API state")
    }

    /// Whether the program has asked for an invocation or reported an initialisation error, waiting up to
    /// `timeout` for either.
    pub fn wait(&self, timeout: Duration) -> Readiness {
        let mut state = self.lock();
        if !state.ready && state.init_error.is_none() {
            state = self
                .changed
                .wait_timeout(state, timeout)
                .expect("runtime API state")
                .0;
        }
        Readiness {
            ready: state.ready,
            init_error: state.init_error.clone(),
        }
    }

    /// Hands an invocation to the program, now if it is waiting or when it next asks.
    pub fn submit(&self, id: &str, payload: &[u8], deadline_ms: i64) {
        let mut state = self.lock();
        state.pending = Some(Pending {
            id: id.to_string(),
            payload: payload.to_vec(),
            deadline_ms,
        });
        state.result = None;
        self.changed.notify_all();
    }

    /// The result of invocation `id`, once the program has posted it, waiting up to `timeout`.
    pub fn take_result(&self, id: &str, timeout: Duration) -> Option<Posted> {
        let mut state = self.lock();
        if state.result.is_none() {
            state = self
                .changed
                .wait_timeout(state, timeout)
                .expect("runtime API state")
                .0;
        }
        match state.result.take() {
            Some((posted, result)) if posted == id => Some(result),
            other => {
                state.result = other;
                None
            }
        }
    }

    /// Stops serving: requests waiting for an invocation are dropped, and no more are accepted.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
        wake(self.addr);
    }

    /// Starts a new environment on the same listener: the old program's waiting requests are dropped, and
    /// what it posts from now on is refused, as is anything submitted to it.
    pub fn reset(&self) {
        let mut state = self.lock();
        let generation = state.generation + 1;
        *state = State {
            generation,
            ..State::default()
        };
        self.changed.notify_all();
    }

    /// Which environment the API serves: it changes with every `reset`.
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    fn handle(&self, mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let mut raw = Vec::new();
        let mut buf = [0; 8192];
        let request = loop {
            if let Some(end) = pbt_http::request_end(&raw, false) {
                match pbt_http::parse_request(&raw[..end]) {
                    Ok(r) => break r,
                    Err(_) => return,
                }
            }
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
        };
        let path = request.path.as_str();
        let answer = match (request.method.as_str(), path.strip_prefix(PREFIX)) {
            ("GET", Some("/invocation/next")) => match self.next() {
                Some(answer) => answer,
                // The environment was discarded while the program waited.
                None => return,
            },
            ("POST", Some(rest)) => self.post(rest, request.body),
            _ if path.starts_with("/2020-01-01/extension") => {
                // The Extensions API is out of scope (ADR 0043).
                json(501, r#"{"errorType":"Extension.NotImplemented"}"#)
            }
            _ => json(404, r#"{"errorType":"InvalidRequest"}"#),
        };
        let _ = stream.write_all(&answer);
    }

    /// Waits for an invocation and answers with it, or `None` if the environment is discarded first.
    fn next(&self) -> Option<Vec<u8>> {
        let mut state = self.lock();
        let generation = state.generation;
        if !state.ready {
            state.ready = true;
            self.changed.notify_all();
        }
        while state.pending.is_none() && !state.closed && state.generation == generation {
            state = self.changed.wait(state).expect("runtime API state");
        }
        if state.closed || state.generation != generation {
            return None;
        }
        let pending = state.pending.take().expect("an invocation");
        state.current = Some(pending.id.clone());
        let n = u64::from_str_radix(&pending.id[24..], 16).unwrap_or(0);
        let headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Lambda-Runtime-Aws-Request-Id".into(), pending.id.clone()),
            (
                "Lambda-Runtime-Deadline-Ms".into(),
                pending.deadline_ms.to_string(),
            ),
            (
                "Lambda-Runtime-Invoked-Function-Arn".into(),
                self.arn.clone(),
            ),
            (
                "Lambda-Runtime-Trace-Id".into(),
                format!("Root=1-00000000-{n:024x};Parent={n:016x};Sampled=0"),
            ),
        ];
        Some(pbt_http::encode_response(
            200,
            "OK",
            &headers,
            &pending.payload,
        ))
    }

    /// `POST /invocation/<id>/response`, `POST /invocation/<id>/error` or `POST /init/error`.
    fn post(&self, rest: &str, body: Vec<u8>) -> Vec<u8> {
        let mut state = self.lock();
        if rest == "/init/error" {
            state.init_error = Some(body);
            self.changed.notify_all();
            return json(202, r#"{"status":"OK"}"#);
        }
        let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
        let ["invocation", id, kind @ ("response" | "error")] = parts[..] else {
            return json(404, r#"{"errorType":"InvalidRequest"}"#);
        };
        if state.current.as_deref() != Some(id) {
            return json(400, r#"{"errorType":"InvalidRequestID"}"#);
        }
        state.current = None;
        let result = if kind == "response" {
            Ok(body)
        } else {
            Err(body)
        };
        state.result = Some((id.to_string(), result));
        self.changed.notify_all();
        json(202, r#"{"status":"OK"}"#)
    }
}

fn json(status: u16, body: &str) -> Vec<u8> {
    let reason = match status {
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Not Implemented",
    };
    pbt_http::encode_response(
        status,
        reason,
        &[("Content-Type".into(), "application/json".into())],
        body.as_bytes(),
    )
}

/// Wakes a thread blocked in `accept` on `addr`, so that it can see it should stop.
fn wake(addr: SocketAddr) {
    let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(100));
}
