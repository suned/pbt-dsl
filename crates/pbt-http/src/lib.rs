//! A minimal blocking HTTP/1.1 client, the first protocol adapter.
//!
//! A request is sent over a fresh byte stream to the SUT, which the SUT runner provides, so the same
//! client works for a plain process (TCP) and for a VM (vsock). Every request sends `Connection: close`,
//! so a single-threaded SUT never waits on an idle kept-alive connection.
//!
//! A response ends after `Content-Length` bytes of body, or at the end of the stream if it has no length.
//! The client does not wait for the stream to close when it has a length: a VM's vsock connection
//! occasionally fails to pass on the guest's close (ADR 0010).

use std::io::{self, Read, Write};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// Sends one request over `stream` and reads the response. `content_type`, if given, is sent as the
/// body's `Content-Type`.
pub fn request(
    stream: &mut dyn ReadWrite,
    method: &str,
    path: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> io::Result<Response> {
    let body = body.unwrap_or("");
    let content_type = content_type
        .map(|t| format!("Content-Type: {t}\r\n"))
        .unwrap_or_default();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: sut\r\nConnection: close\r\n{content_type}Content-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;

    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    loop {
        if let Some(end) = response_end(&raw)
            && raw.len() >= end
        {
            raw.truncate(end);
            break;
        }
        match stream.read(&mut buf)? {
            0 => break,
            n => raw.extend_from_slice(&buf[..n]),
        }
    }
    parse(&raw)
}

/// Where the response in `raw` ends, if its headers are complete and give a `Content-Length`.
fn response_end(raw: &[u8]) -> Option<usize> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let length = head.lines().skip(1).find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    })?;
    Some(split + 4 + length)
}

/// A byte stream to the SUT.
pub trait ReadWrite: Read + Write {}
impl<T: Read + Write + ?Sized> ReadWrite for T {}

fn parse(raw: &[u8]) -> io::Result<Response> {
    let invalid = |msg: &str| io::Error::new(io::ErrorKind::InvalidData, msg.to_string());
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| invalid("no end of headers"))?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| invalid("headers are not UTF-8"))?;
    let status_line = head
        .lines()
        .next()
        .ok_or_else(|| invalid("no status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("bad status line"))?;
    let body =
        String::from_utf8(raw[split + 4..].to_vec()).map_err(|_| invalid("body is not UTF-8"))?;
    Ok(Response { status, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_and_body() {
        let r = parse(b"HTTP/1.0 404 Not Found\r\nContent-Length: 2\r\n\r\nno").unwrap();
        assert_eq!(
            r,
            Response {
                status: 404,
                body: "no".into()
            }
        );
    }

    #[test]
    fn a_response_ends_after_its_content_length() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokEXTRA";
        assert_eq!(response_end(raw), Some(raw.len() - 5));
        assert_eq!(response_end(b"HTTP/1.1 200 OK\r\n\r\nbody"), None);
        assert_eq!(response_end(b"HTTP/1.1 200 OK\r\nContent-Len"), None);
    }

    #[test]
    fn rejects_truncated_headers() {
        assert!(parse(b"HTTP/1.1 200 OK\r\n").is_err());
    }
}
