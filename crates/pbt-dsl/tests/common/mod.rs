//! An in-memory HTTP service for interpreter tests, so that no process is started.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pbt_runner::{Effect, Stream, Sut};

/// A fake service: answers a request with a status and a body.
pub trait Handler: Clone + Send + 'static {
    fn respond(&self, method: &str, path: &str, body: &str) -> (u16, String);

    /// Answers a request, taking `Duration` to do it. The connection waits that long, or until its
    /// timeout passes and it fails, as a real one would. A status of 0 closes the connection without a
    /// response, as a service that was killed does.
    fn serve(&self, method: &str, path: &str, body: &str) -> (u16, String, Duration) {
        let (status, body) = self.respond(method, path, body);
        (status, body, Duration::ZERO)
    }

    /// Whether the fake was killed for needing more memory than its limit (ADR 0024).
    fn out_of_memory(&self) -> bool {
        false
    }

    /// The service's clock is set to `unix_ms` before a request (ADR 0020).
    fn set_clock(&self, unix_ms: i64) {
        let _ = unix_ms;
    }

    /// The effects since the previous call, for a fake whose effects are observed (ADR 0021).
    fn effects(&self) -> Option<Vec<Effect>> {
        None
    }

    /// The effects `effects` would return now, without taking them (ADR 0024).
    fn peek_effects(&self) -> Option<Vec<Effect>> {
        None
    }
}

/// A `Sut` served by a `Handler`.
pub struct Fake<H>(pub H);

impl<H: Handler> Sut for Fake<H> {
    fn connect(&self) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(Conn {
            handler: self.0.clone(),
            request: Vec::new(),
            response: None,
            timeout: Arc::new(Mutex::new(None)),
        }))
    }

    fn set_clock(&mut self, unix_ms: i64) -> io::Result<()> {
        self.0.set_clock(unix_ms);
        Ok(())
    }

    fn effects(&mut self) -> io::Result<Option<Vec<Effect>>> {
        Ok(self.0.effects())
    }

    fn peek_effects(&mut self) -> io::Result<Option<Vec<Effect>>> {
        Ok(self.0.peek_effects())
    }

    fn out_of_memory(&mut self) -> io::Result<bool> {
        Ok(self.0.out_of_memory())
    }
}

/// One connection: collects the request, then serves the response.
struct Conn<H> {
    handler: H,
    request: Vec<u8>,
    response: Option<io::Cursor<Vec<u8>>>,
    timeout: Arc<Mutex<Option<Duration>>>,
}

impl<H: Handler> Stream for Conn<H> {
    fn set_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        *self.timeout.lock().unwrap() = timeout;
        Ok(())
    }
}

impl<H> Write for Conn<H> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.request.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<H: Handler> Read for Conn<H> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.response.is_none() {
            let raw = String::from_utf8(self.request.clone()).expect("UTF-8 request");
            let (head, body) = raw.split_once("\r\n\r\n").expect("a complete request");
            let mut words = head.split(' ');
            let (method, path) = (words.next().unwrap(), words.next().unwrap());
            let (status, body, takes) = self.handler.serve(method, path, body);
            if let Some(timeout) = *self.timeout.lock().unwrap()
                && takes > timeout
            {
                std::thread::sleep(timeout);
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "timed out"));
            }
            std::thread::sleep(takes);
            if status == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "the service closed the connection",
                ));
            }
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            self.response = Some(io::Cursor::new(response.into_bytes()));
        }
        self.response.as_mut().unwrap().read(buf)
    }
}
