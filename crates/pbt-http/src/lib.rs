//! HTTP/1.1 as a codec (ADR 0026): requests to bytes, and bytes to responses. It does no I/O; the framework
//! keeps the connection, its timeouts and its reads.
//!
//! Every request sends `Connection: close`, so a single-threaded SUT never waits on an idle kept-alive
//! connection. A response ends after `Content-Length` bytes of body, or at the end of the stream if it has
//! no length. The framework does not wait for the stream to close when it has a length: a VM's vsock
//! connection occasionally fails to pass on the guest's close (ADR 0010).

use std::io;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// Each header as it was sent, in order.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// The bytes of a request. `headers` are sent as given, after `Host` and `Connection`; a `Content-Length`
/// is added for the body.
pub fn encode_request(
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Vec<u8> {
    let body = body.unwrap_or("");
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: sut\r\nConnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut out = head.into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

/// Where the response in `raw` ends, if its headers are complete and give a `Content-Length`.
pub fn response_end(raw: &[u8]) -> Option<usize> {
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

/// Reads a complete response.
pub fn parse_response(raw: &[u8]) -> io::Result<Response> {
    let invalid = |msg: &str| io::Error::new(io::ErrorKind::InvalidData, msg.to_string());
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| invalid("no end of headers"))?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| invalid("headers are not UTF-8"))?;
    let mut lines = head.lines();
    let status_line = lines.next().ok_or_else(|| invalid("no status line"))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| invalid("bad status line"))?;
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    let body =
        String::from_utf8(raw[split + 4..].to_vec()).map_err(|_| invalid("body is not UTF-8"))?;
    Ok(Response {
        status,
        headers,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_headers_and_body() {
        let r = parse_response(b"HTTP/1.0 404 Not Found\r\nContent-Length: 2\r\nX-A: b\r\n\r\nno")
            .unwrap();
        assert_eq!(
            r,
            Response {
                status: 404,
                headers: vec![
                    ("Content-Length".into(), "2".into()),
                    ("X-A".into(), "b".into())
                ],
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
        assert!(parse_response(b"HTTP/1.1 200 OK\r\n").is_err());
    }

    #[test]
    fn encodes_headers_and_a_length() {
        let raw = encode_request(
            "POST",
            "/a",
            &[("Authorization".into(), "Bearer x".into())],
            Some("hi"),
        );
        assert_eq!(
            String::from_utf8(raw).unwrap(),
            "POST /a HTTP/1.1\r\nHost: sut\r\nConnection: close\r\nAuthorization: Bearer x\r\nContent-Length: 2\r\n\r\nhi"
        );
    }
}
