//! The framework's side of sessions held open across actions, such as subscriptions (ADR 0034). An opening
//! is read until it comes into effect or is refused; then a thread keeps reading the connection for the rest
//! of the test case, answering what the protocol's codec says to answer, and keeps every event and end it
//! reads, with when it arrived. The codec says what the bytes mean (ADR 0026); this module does the I/O.

use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pbt_runner::Stream;

use crate::protocol::{Message, Session};
use crate::value::Value;

/// How long a read of a held connection waits before it looks for something to send.
const POLL: Duration = Duration::from_millis(5);

/// An event on a session, or its end by the service, as it was read.
#[derive(Debug, Clone)]
pub struct Event {
    pub handle: Value,
    /// Whether the service ended the session, rather than sent an event on it.
    pub end: bool,
    pub fields: Vec<(String, Value)>,
    pub at: Instant,
}

/// What became of an opening.
pub enum Opening {
    /// The session came into effect: its handle and the opening's fields.
    Opened(Vec<(String, Value)>),
    /// The service ended it first: the opening's fields.
    Refused(Vec<(String, Value)>),
    /// The connection could not be used.
    Failed(String),
}

/// The sessions of one test case, and everything read on them that no action has taken yet.
#[derive(Default)]
pub struct Sessions {
    held: Vec<Held>,
    events: Arc<Mutex<Vec<Event>>>,
}

/// Bytes for the thread that holds a connection to send, where it says it has sent them, and whether the
/// connection closes once they are sent.
type Outgoing = (Vec<u8>, Sender<()>, bool);

/// A connection held for a session, and the thread that reads it.
struct Held {
    /// The port the session was opened to, as a request names it.
    port: String,
    codec: Arc<Mutex<Box<dyn Session>>>,
    send: Sender<Outgoing>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Sessions {
    /// Opens a session on `stream`: sends what the codec starts with, and reads until `deadline`, until the
    /// service ends the session, or, when `acknowledged`, until it acknowledges it. Events read meanwhile
    /// belong to the action that opened it, or to the refusal.
    pub fn open(
        &mut self,
        port: &str,
        mut stream: Box<dyn Stream>,
        mut codec: Box<dyn Session>,
        kind: &str,
        acknowledged: bool,
        deadline: Instant,
    ) -> Opening {
        if let Err(e) = stream.write_all(&codec.start()) {
            return Opening::Failed(e.to_string());
        }
        let mut early = Vec::new();
        let mut buf = [0; 8192];
        let mut answer = Vec::new();
        'reading: loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                if let Some(Message::End(end)) = codec.expired() {
                    let events: Vec<Vec<(String, Value)>> =
                        early.into_iter().map(|(f, _)| f).collect();
                    return Opening::Refused(codec.refused(&events, &end));
                }
                break;
            }
            if let Err(e) = stream.set_timeout(Some(left)) {
                return Opening::Failed(e.to_string());
            }
            let messages = match stream.read(&mut buf) {
                Ok(0) => codec.closed(),
                Ok(n) => codec.read(&buf[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    continue;
                }
                Err(_) => codec.closed(),
            };
            let now = Instant::now();
            for m in messages {
                match m {
                    Message::Send(bytes) => answer.extend(bytes),
                    Message::Opened if acknowledged => {
                        if let Err(e) = stream.write_all(&answer) {
                            return Opening::Failed(e.to_string());
                        }
                        break 'reading;
                    }
                    Message::Opened => {}
                    Message::Event(fields) => early.push((fields, now)),
                    Message::End(end) => {
                        let events: Vec<Vec<(String, Value)>> =
                            early.into_iter().map(|(f, _)| f).collect();
                        return Opening::Refused(codec.refused(&events, &end));
                    }
                }
            }
            if !answer.is_empty() {
                if let Err(e) = stream.write_all(&answer) {
                    return Opening::Failed(e.to_string());
                }
                answer.clear();
            }
        }
        let handle = Value::Handle(kind.to_string(), self.held.len() as u32);
        let fields = codec.opened(handle.clone());
        {
            let mut events = self.events.lock().expect("events");
            for (fields, at) in early {
                events.push(Event {
                    handle: handle.clone(),
                    end: false,
                    fields,
                    at,
                });
            }
        }
        let codec = Arc::new(Mutex::new(codec));
        let stop = Arc::new(AtomicBool::new(false));
        let (send, receive) = channel();
        let thread = {
            let (codec, stop, events, handle) = (
                Arc::clone(&codec),
                Arc::clone(&stop),
                Arc::clone(&self.events),
                handle.clone(),
            );
            std::thread::spawn(move || hold(stream, codec, receive, stop, events, handle))
        };
        self.held.push(Held {
            port: port.to_string(),
            codec,
            send,
            stop,
            thread: Some(thread),
        });
        Opening::Opened(fields)
    }

    /// Ends a session from the client's side, once what ends it has been sent. Its connection stays open,
    /// so that anything the service still sends on it is read. A session that has already ended, or never
    /// was, is left as it is.
    pub fn close(&mut self, handle: &Value) {
        let Value::Handle(_, n) = handle else {
            return;
        };
        let Some(held) = self.held.get(*n as usize) else {
            return;
        };
        let bytes = held.codec.lock().expect("codec").close();
        if bytes.is_empty() {
            return;
        }
        let (sent, done) = channel();
        if held.send.send((bytes, sent, false)).is_ok() {
            // The thread sends within one poll, unless the connection has ended.
            let _ = done.recv_timeout(pbt_runner::IO_TIMEOUT);
        }
    }

    /// Closes a session's connection from the client's side, without ending the session first, as a client
    /// that goes away does (ADR 0048). Whether the connection was still open.
    pub fn disconnect(&mut self, handle: &Value) -> bool {
        let Value::Handle(_, n) = handle else {
            return false;
        };
        let Some(held) = self.held.get(*n as usize) else {
            return false;
        };
        let bytes = held.codec.lock().expect("codec").disconnect();
        let (sent, done) = channel();
        if held.send.send((bytes, sent, true)).is_err() {
            return false;
        }
        done.recv_timeout(pbt_runner::IO_TIMEOUT).is_ok()
    }

    /// The port a session was opened to, as a request names it.
    pub fn port(&self, handle: &Value) -> Option<&str> {
        let Value::Handle(_, n) = handle else {
            return None;
        };
        self.held.get(*n as usize).map(|h| h.port.as_str())
    }

    /// Takes everything read on the sessions so far.
    pub fn take(&mut self) -> Vec<Event> {
        std::mem::take(&mut *self.events.lock().expect("events"))
    }
}

impl Drop for Sessions {
    fn drop(&mut self) {
        for held in &self.held {
            held.stop.store(true, Ordering::SeqCst);
        }
        for held in &mut self.held {
            if let Some(t) = held.thread.take() {
                let _ = t.join();
            }
        }
    }
}

/// Reads a held connection until the test case ends or the connection does, sending what the codec and
/// `close` give, and keeping every event and end with the time it arrived.
fn hold(
    mut stream: Box<dyn Stream>,
    codec: Arc<Mutex<Box<dyn Session>>>,
    receive: Receiver<Outgoing>,
    stop: Arc<AtomicBool>,
    events: Arc<Mutex<Vec<Event>>>,
    handle: Value,
) {
    let mut buf = [0; 8192];
    if stream.set_timeout(Some(POLL)).is_err() {
        return;
    }
    while !stop.load(Ordering::SeqCst) {
        while let Ok((bytes, sent, last)) = receive.try_recv() {
            if stream.write_all(&bytes).is_err() {
                return;
            }
            if last {
                // The connection closes as the thread lets go of it.
                drop(stream);
                let _ = sent.send(());
                return;
            }
            let _ = sent.send(());
        }
        let (messages, done) = match stream.read(&mut buf) {
            Ok(0) => (codec.lock().expect("codec").closed(), true),
            Ok(n) => (codec.lock().expect("codec").read(&buf[..n]), false),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => (codec.lock().expect("codec").closed(), true),
        };
        let now = Instant::now();
        for m in messages {
            match m {
                Message::Send(bytes) => {
                    if stream.write_all(&bytes).is_err() {
                        return;
                    }
                }
                Message::Opened => {}
                Message::Event(fields) => events.lock().expect("events").push(Event {
                    handle: handle.clone(),
                    end: false,
                    fields,
                    at: now,
                }),
                Message::End(fields) => events.lock().expect("events").push(Event {
                    handle: handle.clone(),
                    end: true,
                    fields,
                    at: now,
                }),
            }
        }
        if done {
            return;
        }
    }
}
