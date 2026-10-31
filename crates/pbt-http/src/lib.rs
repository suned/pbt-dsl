//! HTTP/1.1 as a codec (ADR 0026), in both directions: requests the framework sends and the responses it
//! reads, and requests a SUT sends and the answers it gets. It does no I/O; the framework keeps the
//! connections, their timeouts and their reads.
//!
//! Every request sends `Connection: close`, so a single-threaded SUT never waits on an idle kept-alive
//! connection. A message ends after `Content-Length` bytes of body, after its last chunk, or, for a
//! response without either, at the end of the stream. The framework does not wait for the stream to close
//! when the end is known: a VM's vsock connection occasionally fails to pass on the guest's close
//! (ADR 0010).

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

/// The bytes of a request that asks to upgrade the connection to `protocol`, such as `websocket`, keeping
/// it open (ADR 0034). `headers` are sent as given, after the ones the upgrade needs.
pub fn encode_upgrade(path: &str, protocol: &str, headers: &[(String, String)]) -> Vec<u8> {
    let mut head = format!(
        "GET {path} HTTP/1.1\r\nHost: sut\r\nConnection: Upgrade\r\nUpgrade: {protocol}\r\n"
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    head.into_bytes()
}

/// A response's status line and headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    /// How many bytes they take, up to and including the empty line after them.
    pub len: usize,
    pub status: u16,
    /// Each header as it was sent, in order.
    pub headers: Vec<(String, String)>,
}

/// A response's status line and headers, once all of them have been read. What follows is not read, as
/// after a switch of protocols.
pub fn response_head(raw: &[u8]) -> Option<Head> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    Some(Head {
        len: split + 4,
        status,
        headers,
    })
}

/// A request a SUT sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Each header as it was sent, in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Where the response in `raw` ends, if that is known yet: after `Content-Length` bytes of body, or after
/// the last chunk.
pub fn response_end(raw: &[u8]) -> Option<usize> {
    message_end(raw)
}

/// Where the request in `raw` ends, once all of it has been read: after the head, and a body of
/// `Content-Length` bytes or in chunks. When `closed`, the sender has closed its side, so what was read is
/// all there is.
pub fn request_end(raw: &[u8], closed: bool) -> Option<usize> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    match message_end(raw) {
        Some(end) if end <= raw.len() => Some(end),
        _ if closed => Some(raw.len()),
        // A request with neither a length nor chunks has no body.
        None if !chunked(head) => Some(split + 4),
        _ => None,
    }
}

/// Where a message with a complete head ends: after `Content-Length` bytes, or after its last chunk.
fn message_end(raw: &[u8]) -> Option<usize> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    if chunked(head) {
        let (_, used) = dechunk(&raw[split + 4..])?;
        return Some(split + 4 + used);
    }
    let length = header(head, "content-length")?.parse::<usize>().ok()?;
    Some(split + 4 + length)
}

/// The value of the header `name` in a message's head, without regard to case.
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (n, v) = line.split_once(':')?;
        n.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

fn chunked(head: &str) -> bool {
    header(head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked"))
}

/// A chunked body, once its last chunk has been read, and how many bytes it took.
fn dechunk(data: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut body = Vec::new();
    let mut at = 0;
    loop {
        let line_end = data[at..].windows(2).position(|w| w == b"\r\n")? + at;
        let size_text = String::from_utf8_lossy(&data[at..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        at = line_end + 2;
        if size == 0 {
            // The last chunk, then any trailers, end with an empty line.
            let rest = &data[at..];
            let end = if rest.starts_with(b"\r\n") {
                2
            } else {
                rest.windows(4).position(|w| w == b"\r\n\r\n")? + 4
            };
            return Some((body, at + end));
        }
        if data.len() < at + size + 2 {
            return None;
        }
        body.extend_from_slice(&data[at..at + size]);
        at += size + 2;
    }
}

/// The body of a message after its head, decoded if it is chunked. A chunked body that was cut short is
/// taken as it is.
fn body(head: &str, rest: &[u8]) -> Vec<u8> {
    if chunked(head) {
        if let Some((body, _)) = dechunk(rest) {
            return body;
        }
        return rest.to_vec();
    }
    match header(head, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        Some(length) => rest[..length.min(rest.len())].to_vec(),
        None => rest.to_vec(),
    }
}

/// Reads a complete request a SUT sent.
pub fn parse_request(raw: &[u8]) -> io::Result<Request> {
    let invalid = |msg: &str| io::Error::new(io::ErrorKind::InvalidData, msg.to_string());
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| invalid("no end of headers"))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let mut words = lines
        .next()
        .ok_or_else(|| invalid("no request line"))?
        .split(' ');
    let (Some(method), Some(path)) = (words.next(), words.next()) else {
        return Err(invalid("bad request line"));
    };
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    let body = if raw.len() > split + 4 {
        body(&head, &raw[split + 4..])
    } else {
        Vec::new()
    };
    Ok(Request {
        method: method.to_string(),
        path: path.to_string(),
        headers,
        body,
    })
}

/// The bytes of an answer to a request a SUT sent. The connection is closed after it.
pub fn encode_response(
    status: u16,
    reason: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    out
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
    let body = String::from_utf8(body(head, &raw[split + 4..]))
        .map_err(|_| invalid("body is not UTF-8"))?;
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
    fn a_chunked_response_ends_after_its_last_chunk() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\nEXTRA";
        assert_eq!(response_end(raw), Some(raw.len() - 5));
        assert_eq!(response_end(&raw[..raw.len() - 9]), None);
        assert_eq!(parse_response(&raw[..raw.len() - 5]).unwrap().body, "ok");
    }

    #[test]
    fn reads_a_request_once_its_body_is_complete() {
        let head = b"POST /events HTTP/1.1\r\nHost: h\r\nContent-Length: 4\r\n\r\n";
        let mut read = head.to_vec();
        read.extend_from_slice(b"ab");
        assert_eq!(request_end(&read, false), None);
        assert_eq!(request_end(&read, true), Some(read.len()));
        read.extend_from_slice(b"cd");
        assert_eq!(request_end(&read, false), Some(read.len()));
        let r = parse_request(&read).unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/events"));
        assert_eq!(r.headers[0], ("Host".into(), "h".into()));
        assert_eq!(r.body, b"abcd");

        let chunked =
            b"PUT /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n";
        assert_eq!(request_end(chunked, false), Some(chunked.len()));
        assert_eq!(request_end(&chunked[..chunked.len() - 5], false), None);
        assert_eq!(parse_request(chunked).unwrap().body, b"abc");

        let get = b"GET / HTTP/1.1\r\n\r\n";
        assert_eq!(request_end(get, false), Some(get.len()));
        assert_eq!(parse_request(get).unwrap().body, b"");
    }

    #[test]
    fn encodes_an_answer() {
        assert_eq!(
            encode_response(204, "No Content", &[], b""),
            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }

    #[test]
    fn an_upgrade_keeps_the_connection() {
        let raw = encode_upgrade("/ws", "websocket", &[("A".into(), "b".into())]);
        assert_eq!(
            String::from_utf8(raw).unwrap(),
            "GET /ws HTTP/1.1\r\nHost: sut\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nA: b\r\n\r\n"
        );
        let answer = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n\x81\x00";
        let head = response_head(answer).unwrap();
        assert_eq!((head.len, head.status), (answer.len() - 2, 101));
        assert_eq!(
            head.headers,
            [("Upgrade".to_string(), "websocket".to_string())]
        );
        assert_eq!(response_head(b"HTTP/1.1 101 Switching"), None);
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
