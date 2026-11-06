//! Runs the imitated dependencies of a test case (ADR 0037, 0038). Each listens on a port of the host, where
//! the service, or the VM's network on its behalf, connects to it. The framework owns the connections: it
//! reads each request with the HTTP adapter's server direction, hands it to the imitation, and holds the
//! connection open while the imitation holds the request, until a later operation or a move of the clock
//! answers it. The imitation's state is a value, which the model keeps a copy of after every step.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pbt_imitation::{
    Answer, Chooser, Handled, Instance, Observed, Performed, Refusal, Request, Val,
};

use crate::check::DependencyDef;

/// How long the service must have sent nothing new before a step counts as done, once every imitation is
/// idle: what it does in reply to its last answer comes this soon or not as part of the step.
const QUIET: Duration = Duration::from_millis(25);

/// The imitated dependencies of one test case, in the order the specification declares them.
pub struct Infra {
    hosts: Vec<Host>,
    /// The framework's own consumers of each dependency, by its index: Lambda's pollers (ADR 0043), each
    /// with whether it is waiting for messages.
    consumers: Mutex<Vec<(usize, Consumer)>>,
}

/// Whether one of the framework's own consumers is waiting for messages, with nothing in progress.
pub type Consumer = Box<dyn Fn() -> bool + Send + Sync>;

struct Host {
    shared: Arc<Shared>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
}

struct Inner {
    instance: Box<dyn Instance>,
    now: i64,
    next_id: u64,
    /// Where to send the answer to each held request.
    held: BTreeMap<u64, Sender<Answer>>,
    /// Requests being handled.
    busy: usize,
    /// When the service last sent a request that was not only a poll.
    last_activity: Instant,
    /// Requests outside what the imitation implements, for the report (ADR 0037).
    unsupported: Vec<String>,
}

impl Infra {
    /// Starts each dependency's imitation, listening on a free port of 127.0.0.1.
    pub fn start(dependencies: &[DependencyDef]) -> io::Result<Infra> {
        let mut hosts = Vec::new();
        for d in dependencies {
            let instance = create(d).map_err(io::Error::other)?;
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            listener.set_nonblocking(true)?;
            let addr = listener.local_addr()?;
            let shared = Arc::new(Shared {
                inner: Mutex::new(Inner {
                    instance,
                    now: crate::interpret::START,
                    next_id: 0,
                    held: BTreeMap::new(),
                    busy: 0,
                    last_activity: Instant::now(),
                    unsupported: Vec::new(),
                }),
                changed: Condvar::new(),
            });
            let stop = Arc::new(AtomicBool::new(false));
            let (s, st) = (Arc::clone(&shared), Arc::clone(&stop));
            thread::spawn(move || accept(listener, s, st));
            hosts.push(Host { shared, addr, stop });
        }
        Ok(Infra {
            hosts,
            consumers: Mutex::new(Vec::new()),
        })
    }

    /// Adds one of the framework's own consumers of dependency `i`, such as a Lambda event source's poller
    /// (ADR 0043). A step is then over for the dependency once each of its consumers waits for messages
    /// again, in a receive the imitation holds, even with messages still in flight: the framework knows that
    /// no one will act on them.
    pub fn add_consumer(&self, i: usize, waiting: Consumer) {
        self.consumers.lock().expect("consumers").push((i, waiting));
    }

    /// Whether dependency `i`, holding `held` requests, has consumers of the framework's own, all of them
    /// waiting for messages.
    fn consumed(&self, i: usize, held: usize) -> bool {
        let consumers = self.consumers.lock().expect("consumers");
        let mine: Vec<&Consumer> = consumers
            .iter()
            .filter(|(d, _)| *d == i)
            .map(|(_, c)| c)
            .collect();
        !mine.is_empty() && held >= mine.len() && mine.iter().all(|waiting| waiting())
    }

    /// Where each dependency listens on the host, by its index: `127.0.0.1:<port>`.
    pub fn addr(&self, i: usize) -> SocketAddr {
        self.hosts[i].addr
    }

    /// Sets the time on the service's clock, and gives what is due by then to the requests held.
    pub fn advance(&self, now: i64) {
        for h in &self.hosts {
            let mut inner = h.shared.inner.lock().expect("imitation");
            inner.now = inner.now.max(now);
            let now = inner.now;
            let answers = inner.instance.advance(now, &mut pbt_imitation::WellBehaved);
            route(&mut inner, answers);
            h.shared.changed.notify_all();
        }
    }

    /// Performs one of dependency `i`'s operations, and answers the held requests it makes due.
    pub fn perform(
        &self,
        i: usize,
        operation: &str,
        resource: &str,
        args: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        let h = &self.hosts[i];
        let mut inner = h.shared.inner.lock().expect("imitation");
        let now = inner.now;
        let mut performed = inner.instance.perform(now, operation, resource, args, c)?;
        // The service has something new only when a request of its own is answered.
        if !performed.answers.is_empty() {
            inner.last_activity = Instant::now();
        }
        route(&mut inner, std::mem::take(&mut performed.answers));
        h.shared.changed.notify_all();
        Ok(performed)
    }

    /// Waits until the service is done with the step, or `deadline` passes: every imitation is idle, no
    /// request is being handled, and the service has sent nothing new for a moment (ADR 0037). Whether it
    /// was done.
    pub fn settle(&self, deadline: Instant) -> bool {
        loop {
            let now = Instant::now();
            let mut wait = None;
            for (i, h) in self.hosts.iter().enumerate() {
                let inner = h.shared.inner.lock().expect("imitation");
                if inner.busy > 0 || !(inner.instance.idle() || self.consumed(i, inner.held.len()))
                {
                    wait = Some(Duration::from_millis(2));
                    break;
                }
                let quiet = inner.last_activity + QUIET;
                if quiet > now {
                    wait = Some(wait.map_or(quiet - now, |w: Duration| w.max(quiet - now)));
                }
            }
            let Some(wait) = wait else {
                return true;
            };
            if now >= deadline {
                return false;
            }
            thread::sleep(wait.min(deadline - now).max(Duration::from_millis(1)));
        }
    }

    /// A copy of each imitation's state.
    pub fn snapshot(&self) -> Vec<Box<dyn Instance>> {
        self.hosts
            .iter()
            .map(|h| {
                h.shared
                    .inner
                    .lock()
                    .expect("imitation")
                    .instance
                    .clone_box()
            })
            .collect()
    }

    /// What the service did to each imitation since the last call, by the imitation's index.
    pub fn observations(&self) -> Vec<(usize, Observed)> {
        let mut out = Vec::new();
        for (i, h) in self.hosts.iter().enumerate() {
            let mut inner = h.shared.inner.lock().expect("imitation");
            out.extend(inner.instance.observations().into_iter().map(|o| (i, o)));
        }
        out
    }

    /// The requests outside what the imitations implement since the last call, by the imitation's index.
    pub fn unsupported(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        for (i, h) in self.hosts.iter().enumerate() {
            let mut inner = h.shared.inner.lock().expect("imitation");
            out.extend(inner.unsupported.drain(..).map(|u| (i, u)));
        }
        out
    }
}

impl Drop for Infra {
    fn drop(&mut self) {
        for h in &self.hosts {
            h.stop.store(true, Ordering::SeqCst);
            // Held connections close when their answer can no longer come.
            h.shared.inner.lock().expect("imitation").held.clear();
        }
    }
}

/// A dependency's imitation at the start of a test case.
pub fn create(d: &DependencyDef) -> Result<Box<dyn Instance>, String> {
    crate::imitation::imitation(&d.imitation)
        .expect("checked: a known imitation")
        .create(&d.settings, &d.resources)
}

fn route(inner: &mut Inner, answers: Vec<(u64, Answer)>) {
    for (id, answer) in answers {
        if let Some(tx) = inner.held.remove(&id) {
            let _ = tx.send(answer);
        }
    }
}

fn accept(listener: TcpListener, shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = Arc::clone(&shared);
                thread::spawn(move || {
                    let _ = serve(stream, &shared);
                });
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return,
        }
    }
}

/// Reads one request on a connection and answers it. Every answer closes its connection
/// (`Connection: close`), as the framework's own requests do.
fn serve(mut stream: TcpStream, shared: &Shared) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    let mut buf = Vec::new();
    {
        let end = loop {
            if let Some(end) = pbt_http::request_end(&buf, false) {
                break end;
            }
            let mut chunk = [0; 8192];
            let n = stream.read(&mut chunk)?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);
        };
        let raw: Vec<u8> = buf.drain(..end).collect();
        let parsed = pbt_http::parse_request(&raw)?;
        let request = Request {
            method: parsed.method,
            path: parsed.path,
            headers: parsed.headers,
            body: parsed.body,
        };
        let host = request.header("Host").unwrap_or_default().to_string();
        let held: Receiver<Answer>;
        {
            let mut inner = shared.inner.lock().expect("imitation");
            inner.busy += 1;
            let id = inner.next_id;
            inner.next_id += 1;
            let now = inner.now;
            let handled =
                inner
                    .instance
                    .handle(now, id, &host, &request, &mut pbt_imitation::WellBehaved);
            inner.busy -= 1;
            shared.changed.notify_all();
            match handled {
                Handled::Answer { answer, poll } => {
                    if !poll {
                        inner.last_activity = Instant::now();
                    }
                    drop(inner);
                    return write(&mut stream, &answer);
                }
                Handled::Unsupported(what) => {
                    inner.last_activity = Instant::now();
                    inner.unsupported.push(what.clone());
                    drop(inner);
                    let answer = Answer {
                        status: 501,
                        headers: vec![("Content-Type".into(), "text/plain".into())],
                        body: format!("not imitated: {what}").into_bytes(),
                    };
                    return write(&mut stream, &answer);
                }
                Handled::Held => {
                    let (tx, rx) = mpsc::channel();
                    inner.held.insert(id, tx);
                    inner.last_activity = Instant::now();
                    held = rx;
                }
            }
        }
        match held.recv() {
            Ok(answer) => write(&mut stream, &answer),
            // The test case is over.
            Err(_) => Ok(()),
        }
    }
}

fn write(stream: &mut TcpStream, answer: &Answer) -> io::Result<()> {
    let bytes = pbt_http::encode_response(
        answer.status,
        reason(answer.status),
        &answer.headers,
        &answer.body,
    );
    stream.write_all(&bytes)?;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "",
    }
}

/// The address the service is given for each dependency, by name: where it listens on the host.
pub fn addresses(infra: &Infra, dependencies: &[DependencyDef]) -> BTreeMap<String, String> {
    dependencies
        .iter()
        .enumerate()
        .map(|(i, d)| (d.name.clone(), infra.addr(i).to_string()))
        .collect()
}
