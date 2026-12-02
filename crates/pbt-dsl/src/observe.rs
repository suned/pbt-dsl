//! What live services send each other, carried and recorded by the framework (ADR 0063). A dependency
//! imitated from a specification that the run runs live is reached where the imitation would be, at a
//! listener on the host, which passes each request on to the live service and its answer back, and keeps
//! both. Each step then reads the requests back into the live specification's actions.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pbt_runner::IO_TIMEOUT;

/// A request one live service sent another, and what came back.
#[derive(Debug, Clone)]
pub struct Exchange {
    /// The dependency it was sent to, by its index, and the port, by the name the sender's specification
    /// reaches it by.
    pub dependency: usize,
    pub entry: String,
    /// The request, as sent, and the answer, as received; empty when none came.
    pub request: Vec<u8>,
    pub answer: Vec<u8>,
}

/// The listeners for one test case, and what they recorded since the last look.
pub struct Observer {
    addrs: Vec<((usize, String), SocketAddr)>,
    log: Arc<Mutex<Vec<Exchange>>>,
    busy: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Observer {
    /// Listens for each of `targets`, a dependency's index, a port's name and the address of the live
    /// service behind it.
    pub fn start(targets: &[(usize, String, SocketAddr)]) -> std::io::Result<Observer> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let busy = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let mut addrs = Vec::new();
        for (dependency, entry, target) in targets {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            listener.set_nonblocking(true)?;
            addrs.push(((*dependency, entry.clone()), listener.local_addr()?));
            let (log, busy, stop) = (Arc::clone(&log), Arc::clone(&busy), Arc::clone(&stop));
            let (dependency, entry, target) = (*dependency, entry.clone(), *target);
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (log, busy, entry) =
                                (Arc::clone(&log), Arc::clone(&busy), entry.clone());
                            std::thread::spawn(move || {
                                carry(stream, target, dependency, &entry, &log, &busy)
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(2)),
                    }
                }
            });
        }
        Ok(Observer {
            addrs,
            log,
            busy,
            stop,
        })
    }

    /// Where the services reach port `entry` of dependency `dependency`.
    pub fn addr(&self, dependency: usize, entry: &str) -> Option<SocketAddr> {
        self.addrs
            .iter()
            .find(|((d, e), _)| *d == dependency && e == entry)
            .map(|(_, a)| *a)
    }

    /// Waits until no request is being carried, or until `deadline`.
    pub fn settle(&self, deadline: Instant) {
        let _timer = pbt_runtime::timing::start("wait.observer");
        while self.busy.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// What was carried since the last look, in the order the answers came back.
    pub fn take(&self) -> Vec<Exchange> {
        std::mem::take(&mut *self.log.lock().expect("the observer's log"))
    }
}

/// Carries the requests on one connection to `target`, one connection there for each, and records them.
fn carry(
    mut client: TcpStream,
    target: SocketAddr,
    dependency: usize,
    entry: &str,
    log: &Mutex<Vec<Exchange>>,
    busy: &AtomicUsize,
) {
    let _timer = pbt_runtime::timing::start("observer.exchange");
    let _ = client.set_nonblocking(false);
    let _ = client.set_read_timeout(Some(IO_TIMEOUT * 6));
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    // A request, as much as the client sent of it.
    let mut closed = false;
    let end = loop {
        if let Some(end) = pbt_http::request_end(&raw, closed) {
            break Some(end);
        }
        if closed {
            break None;
        }
        match client.read(&mut buf) {
            Ok(0) | Err(_) => closed = true,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
    };
    let Some(end) = end.filter(|&e| e > 0) else {
        return;
    };
    let request: Vec<u8> = raw[..end].to_vec();
    busy.fetch_add(1, Ordering::SeqCst);
    let answer = pbt_runtime::timing::time("observer.exchange: forward", || {
        forward(&request, target).unwrap_or_default()
    });
    // Each answer closes its connection, as the framework's own requests do.
    let shown = match pbt_http::parse_response(&answer) {
        Ok(r) if !answer.is_empty() => {
            let headers: Vec<(String, String)> = r
                .headers
                .into_iter()
                .filter(|(n, _)| {
                    !["content-length", "transfer-encoding", "connection"]
                        .contains(&n.to_ascii_lowercase().as_str())
                })
                .collect();
            pbt_http::encode_response(r.status, "", &headers, r.body.as_bytes())
        }
        _ => pbt_http::encode_response(502, "Bad Gateway", &[], b""),
    };
    let _ = client.write_all(&shown);
    let _ = client.flush();
    log.lock().expect("the observer's log").push(Exchange {
        dependency,
        entry: entry.to_string(),
        request,
        answer,
    });
    busy.fetch_sub(1, Ordering::SeqCst);
}

/// Sends `request` to `target` and reads the whole answer.
fn forward(request: &[u8], target: SocketAddr) -> std::io::Result<Vec<u8>> {
    let mut stream = TcpStream::connect_timeout(&target, IO_TIMEOUT)?;
    stream.set_read_timeout(Some(IO_TIMEOUT * 6))?;
    stream.write_all(request)?;
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    loop {
        if let Some(end) = pbt_http::response_end(&raw)
            && raw.len() >= end
        {
            raw.truncate(end);
            return Ok(raw);
        }
        match stream.read(&mut buf)? {
            0 => return Ok(raw),
            n => raw.extend_from_slice(&buf[..n]),
        }
    }
}
