//! A function URL (ADR 0043): an HTTP listener in front of a function. Each request becomes an event in
//! payload format 2.0, and the function's response becomes the HTTP response.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::{Function, Outcome, base64};

/// A function URL, serving until it is dropped, which also stops the function.
pub struct FunctionUrl {
    addr: SocketAddr,
    function: Arc<Function>,
    stopped: Arc<AtomicBool>,
    timeout: Duration,
}

impl FunctionUrl {
    /// Serves the function's URL on `listener`. `timeout` is the function's, which a request may wait.
    pub fn serve(function: Arc<Function>, listener: TcpListener, timeout: Duration) -> FunctionUrl {
        let addr = listener.local_addr().expect("a bound listener");
        let stopped = Arc::new(AtomicBool::new(false));
        let serving = Arc::clone(&function);
        let stop = Arc::clone(&stopped);
        thread::spawn(move || {
            let mut requests = 0u64;
            for stream in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let function = Arc::clone(&serving);
                let n = requests;
                requests += 1;
                thread::spawn(move || answer(&function, stream, addr, n));
            }
        });
        FunctionUrl {
            addr,
            function,
            stopped,
            timeout,
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn function(&self) -> &Function {
        &self.function
    }
}

impl Drop for FunctionUrl {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        crate::wake(self.addr);
        self.function.stop();
    }
}

impl pbt_runner::Sut for FunctionUrl {
    fn connect(&self) -> io::Result<Box<dyn pbt_runner::Stream>> {
        let stream = TcpStream::connect_timeout(&self.addr, pbt_runner::IO_TIMEOUT)?;
        // A request waits for the function, for as long as its timeout allows.
        let wait = pbt_runner::IO_TIMEOUT.max(self.timeout + Duration::from_secs(1));
        stream.set_read_timeout(Some(wait))?;
        stream.set_write_timeout(Some(pbt_runner::IO_TIMEOUT))?;
        Ok(Box::new(stream))
    }
}

/// Reads one request, invokes the function with it, and answers.
fn answer(function: &Function, mut stream: TcpStream, addr: SocketAddr, n: u64) {
    let _ = stream.set_read_timeout(Some(pbt_runner::IO_TIMEOUT));
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    let mut closed = false;
    let request = loop {
        if let Some(end) = pbt_http::request_end(&raw, closed) {
            match pbt_http::parse_request(&raw[..end]) {
                Ok(r) => break r,
                Err(_) => return,
            }
        }
        if closed {
            return;
        }
        match stream.read(&mut buf) {
            Ok(0) => closed = true,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(_) => return,
        }
    };
    let id = format!("pbt-url-{n:08}");
    let event = event(&request, &id, crate::unix_ms(), &addr.to_string());
    let outcome = function.invoke(event.to_string().as_bytes());
    let (status, headers, body) = response(&outcome);
    let _ = stream.write_all(&pbt_http::encode_response(
        status,
        reason(status),
        &headers,
        &body,
    ));
}

/// The event a function URL invokes the function with for `request`, in payload format 2.0.
pub fn event(request: &pbt_http::Request, request_id: &str, now_ms: i64, domain: &str) -> Value {
    let (raw_path, raw_query) = request
        .path
        .split_once('?')
        .unwrap_or((request.path.as_str(), ""));
    let mut headers: Map<String, Value> = Map::new();
    let mut cookies: Vec<Value> = Vec::new();
    let mut content_type = None;
    for (name, value) in &request.headers {
        let name = name.to_ascii_lowercase();
        if name == "cookie" {
            cookies.extend(value.split(';').map(|c| Value::from(c.trim())));
            continue;
        }
        if name == "content-type" {
            content_type = Some(value.clone());
        }
        // Repeated headers are joined by commas.
        let joined = match headers.get(&name) {
            Some(Value::String(earlier)) => format!("{earlier},{value}"),
            _ => value.clone(),
        };
        headers.insert(name, Value::from(joined));
    }
    for (name, value) in [
        ("x-forwarded-for", "127.0.0.1"),
        ("x-forwarded-proto", "https"),
        ("x-forwarded-port", "443"),
    ] {
        headers.entry(name).or_insert_with(|| Value::from(value));
    }
    let user_agent = headers
        .get("user-agent")
        .cloned()
        .unwrap_or(Value::from(""));
    let mut event = json!({
        "version": "2.0",
        "routeKey": "$default",
        "rawPath": raw_path,
        "rawQueryString": raw_query,
    });
    let o = event.as_object_mut().expect("an object");
    if !cookies.is_empty() {
        o.insert("cookies".into(), Value::from(cookies));
    }
    o.insert("headers".into(), Value::from(headers));
    if !raw_query.is_empty() {
        let mut params: Map<String, Value> = Map::new();
        for pair in raw_query.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let (k, v) = (percent_decode(k), percent_decode(v));
            // Repeated parameters are joined by commas.
            let joined = match params.get(&k) {
                Some(Value::String(earlier)) => format!("{earlier},{v}"),
                _ => v,
            };
            params.insert(k, Value::from(joined));
        }
        o.insert("queryStringParameters".into(), Value::from(params));
    }
    o.insert(
        "requestContext".into(),
        json!({
            "accountId": "anonymous",
            "apiId": "pbt",
            "domainName": domain,
            "domainPrefix": domain.split('.').next().unwrap_or(domain),
            "http": {
                "method": request.method,
                "path": raw_path,
                "protocol": "HTTP/1.1",
                "sourceIp": "127.0.0.1",
                "userAgent": user_agent,
            },
            "requestId": request_id,
            "routeKey": "$default",
            "stage": "$default",
            "time": clf_time(now_ms),
            "timeEpoch": now_ms,
        }),
    );
    if !request.body.is_empty() {
        if content_type.as_deref().is_some_and(is_text) {
            o.insert(
                "body".into(),
                Value::from(String::from_utf8_lossy(&request.body).into_owned()),
            );
            o.insert("isBase64Encoded".into(), Value::from(false));
        } else {
            o.insert("body".into(), Value::from(base64::encode(&request.body)));
            o.insert("isBase64Encoded".into(), Value::from(true));
        }
    } else {
        o.insert("isBase64Encoded".into(), Value::from(false));
    }
    event
}

/// The HTTP response a function URL answers with for an invocation's outcome: the `statusCode`, `headers`,
/// `cookies` and `body` of the function's response; `200` with the response as a JSON body for JSON
/// without a `statusCode`; and `502` for a function error.
pub fn response(outcome: &Outcome) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let read = match outcome {
        Outcome::Response(raw) => read(raw),
        _ => None,
    };
    read.unwrap_or_else(|| {
        (
            502,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            br#"{"Message":"Internal Server Error"}"#.to_vec(),
        )
    })
}

/// What a function's response in payload format 2.0 asks for: its `statusCode`, `headers`, `cookies` and
/// `body`, or `200` with the response as a JSON body for JSON without a `statusCode`. `None` when it
/// cannot be read.
pub fn read(raw: &[u8]) -> Option<crate::rest::Response> {
    let value = serde_json::from_slice::<Value>(raw).ok()?;
    let Some(status) = value.get("statusCode") else {
        return Some((
            200,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            raw.to_vec(),
        ));
    };
    let status = status.as_u64().and_then(|s| u16::try_from(s).ok())?;
    let mut headers = Vec::new();
    if let Some(Value::Object(h)) = value.get("headers") {
        for (name, v) in h {
            let v = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            headers.push((name.clone(), v));
        }
    }
    if let Some(Value::Array(cookies)) = value.get("cookies") {
        for c in cookies.iter().filter_map(Value::as_str) {
            headers.push(("Set-Cookie".to_string(), c.to_string()));
        }
    }
    let body = match value.get("body") {
        Some(Value::String(s)) if value.get("isBase64Encoded") == Some(&Value::Bool(true)) => {
            base64::decode(s)?
        }
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    Some((status, headers, body))
}

/// Whether a function URL passes a body of this content type as text rather than base64.
fn is_text(content_type: &str) -> bool {
    let t = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    t.starts_with("text/")
        || [
            "application/json",
            "application/xml",
            "application/javascript",
            "application/x-www-form-urlencoded",
        ]
        .contains(&t.as_str())
        || t.ends_with("+json")
        || t.ends_with("+xml")
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A time as a function URL's `requestContext.time` writes it: `05/Nov/2026:12:00:00 +0000`.
pub(crate) fn clf_time(unix_ms: i64) -> String {
    let secs = unix_ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{day:02}/{}/{year}:{:02}:{:02}:{:02} +0000",
        MONTHS[(month - 1) as usize],
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "Status",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(path: &str, headers: &[(&str, &str)], body: &[u8]) -> pbt_http::Request {
        pbt_http::Request {
            method: "POST".into(),
            path: path.into(),
            headers: headers
                .iter()
                .map(|(n, v)| (n.to_string(), v.to_string()))
                .collect(),
            body: body.to_vec(),
        }
    }

    #[test]
    fn a_request_becomes_an_event_in_payload_format_2() {
        let r = request(
            "/referrals/a?x=1&x=2&y=a%20b",
            &[
                ("X-User", "a"),
                ("Accept", "text/plain"),
                ("Accept", "application/json"),
                ("Cookie", "s=1; t=2"),
                ("Content-Type", "application/json"),
            ],
            br#"{"k":1}"#,
        );
        let e = event(&r, "req-1", 1_793_880_000_000, "127.0.0.1:4000");
        assert_eq!(e["version"], "2.0");
        assert_eq!(e["rawPath"], "/referrals/a");
        assert_eq!(e["rawQueryString"], "x=1&x=2&y=a%20b");
        assert_eq!(e["queryStringParameters"], json!({"x": "1,2", "y": "a b"}));
        assert_eq!(e["headers"]["x-user"], "a");
        assert_eq!(e["headers"]["accept"], "text/plain,application/json");
        assert_eq!(e["headers"].get("cookie"), None);
        assert_eq!(e["cookies"], json!(["s=1", "t=2"]));
        assert_eq!(e["requestContext"]["http"]["method"], "POST");
        assert_eq!(e["requestContext"]["time"], "05/Nov/2026:12:00:00 +0000");
        assert_eq!(e["body"], r#"{"k":1}"#);
        assert_eq!(e["isBase64Encoded"], false);

        let binary = event(
            &request("/", &[("Content-Type", "image/png")], b"\x89P"),
            "r",
            0,
            "d",
        );
        assert_eq!(binary["body"], "iVA=");
        assert_eq!(binary["isBase64Encoded"], true);
        assert_eq!(binary.get("queryStringParameters"), None);
    }

    #[test]
    fn a_response_becomes_http() {
        let r = |s: &str| response(&Outcome::Response(s.as_bytes().to_vec()));
        assert_eq!(
            r(
                r#"{"statusCode":404,"headers":{"Content-Type":"application/json"},"body":"{\"error\":\"not_found\"}"}"#
            ),
            (
                404,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"error":"not_found"}"#.to_vec()
            )
        );
        assert_eq!(
            r(r#"{"statusCode":200,"body":"aGk=","isBase64Encoded":true,"cookies":["a=1"]}"#),
            (
                200,
                vec![("Set-Cookie".into(), "a=1".into())],
                b"hi".to_vec()
            )
        );
        // JSON without a `statusCode` is the body of a `200`.
        assert_eq!(
            r(r#"{"error":"not_found"}"#),
            (
                200,
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"error":"not_found"}"#.to_vec()
            )
        );
        assert_eq!(response(&Outcome::Error(b"{}".to_vec())).0, 502);
        assert_eq!(response(&Outcome::TimedOut(Duration::from_secs(1))).0, 502);
        assert_eq!(r("not json").0, 502);
    }
}
