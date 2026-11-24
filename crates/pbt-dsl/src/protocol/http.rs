//! The `http` protocol: `do http <METHOD> "<path>" to <service>.<port> [with headers {…}, body <value>]`, and
//! the response fields `status` (an integer), `headers` and `body` (text, or JSON matched against a
//! pattern).

use serde_json::Value as Json;

use super::{
    Adapter, Arg, Declaration, Encoded, FieldType, HeadPart, Received, ResponseField, Settings,
};
use crate::value::Value;

pub(crate) const METHODS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

pub struct Http {
    declaration: Declaration,
}

impl Http {
    pub fn new() -> Http {
        let field = |name: &str, ty| ResponseField {
            name: name.into(),
            ty,
            left_out: None,
        };
        Http {
            declaration: Declaration {
                name: "http".into(),
                head: vec![
                    HeadPart::Choice {
                        name: "METHOD".into(),
                        words: METHODS.iter().map(|m| m.to_string()).collect(),
                    },
                    HeadPart::Slot {
                        name: "path".into(),
                        ty: FieldType::Path,
                        constant: false,
                    },
                ],
                request_fields: vec![
                    ("headers".into(), FieldType::Headers),
                    ("body".into(), FieldType::Body),
                ],
                response_fields: vec![
                    field("status", FieldType::Integer),
                    field("headers", FieldType::Headers),
                    field("body", FieldType::Body),
                ],
                settings: Vec::new(),
                beneath: None,
                session: None,
            },
        }
    }
}

impl Adapter for Http {
    fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    fn encode(&self, args: &[(String, Arg)], _: &Settings) -> Encoded {
        let mut method = "GET";
        let mut path = "/";
        let mut headers: Vec<(String, String)> = Vec::new();
        let mut body = None;
        for (name, arg) in args {
            match (name.as_str(), arg) {
                ("METHOD", Arg::Word(m)) => method = m,
                ("path", Arg::Text(p)) => path = p,
                ("headers", Arg::Headers(h)) => headers.extend(h.iter().cloned()),
                ("body", Arg::Text(t)) => body = Some((t.clone(), false)),
                ("body", Arg::Json(j)) => body = Some((j.to_string(), true)),
                _ => unreachable!("checked: an http request's fields"),
            }
        }
        // A JSON body is sent as `application/json`, unless the request says otherwise.
        let has =
            |h: &[(String, String)], n: &str| h.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
        if matches!(body, Some((_, true))) && !has(&headers, "content-type") {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        Encoded::Bytes(pbt_http::encode_request(
            method,
            path,
            &headers,
            body.as_ref().map(|(b, _)| b.as_str()),
        ))
    }

    fn complete(&self, raw: &[u8]) -> Option<usize> {
        pbt_http::response_end(raw)
    }

    fn decode(&self, received: Received) -> Result<Vec<(String, Value)>, String> {
        let Received::Bytes(raw) = received else {
            unreachable!("http reads bytes")
        };
        let r = pbt_http::parse_response(raw).map_err(|e| e.to_string())?;
        Ok(vec![
            ("status".into(), Value::Num(i64::from(r.status))),
            ("headers".into(), headers(&r.headers)),
            ("body".into(), Value::Text(r.body)),
        ])
    }
    fn request_end(&self, raw: &[u8], closed: bool) -> Option<usize> {
        pbt_http::request_end(raw, closed)
    }

    fn decode_request(&self, raw: &[u8]) -> Result<Vec<(String, Value)>, String> {
        let r = pbt_http::parse_request(raw).map_err(|e| e.to_string())?;
        Ok(vec![
            ("METHOD".into(), Value::Text(r.method)),
            ("path".into(), Value::Text(r.path)),
            ("headers".into(), headers(&r.headers)),
            (
                "body".into(),
                Value::Text(String::from_utf8_lossy(&r.body).into_owned()),
            ),
        ])
    }

    fn encode_answer(&self, fields: &[(String, Arg)]) -> Vec<u8> {
        let mut status = 204;
        let mut headers = Vec::new();
        let mut body = Vec::new();
        for (name, arg) in fields {
            match (name.as_str(), arg) {
                ("status", Arg::Integer(n)) => status = u16::try_from(*n).unwrap_or(500),
                ("headers", Arg::Headers(h)) => headers.extend(h.iter().cloned()),
                ("body", Arg::Text(t)) => body = t.clone().into_bytes(),
                ("body", Arg::Json(j)) => {
                    body = j.to_string().into_bytes();
                    headers.push(("Content-Type".into(), "application/json".into()));
                }
                _ => unreachable!("an http answer's fields"),
            }
        }
        pbt_http::encode_response(status, reason(status), &headers, &body)
    }
}

/// The reason phrase of a status, for answers.
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// Headers as the model sees them: an object from each name, in lowercase, to its value. A header sent
/// several times has its values joined with `, `, as HTTP allows.
pub fn headers(raw: &[(String, String)]) -> Value {
    let mut out: std::collections::BTreeMap<String, Value> = Default::default();
    for (name, value) in raw {
        let key = name.to_ascii_lowercase();
        let joined = match out.remove(&key) {
            Some(Value::Text(prev)) => format!("{prev}, {value}"),
            _ => value.clone(),
        };
        out.insert(key, Value::Text(joined));
    }
    Value::Object(out)
}

/// The fields of an HTTP response, as JSON, for messages about a response another protocol could not read.
pub fn describe(fields: &[(String, Value)]) -> String {
    let get = |n: &str| fields.iter().find(|(k, _)| k == n).map(|(_, v)| v);
    let status = get("status").map_or(String::new(), |s| s.to_string());
    let body = get("body").map_or(String::new(), |b| match b {
        Value::Text(t) => Json::String(t.clone()).to_string(),
        other => other.to_string(),
    });
    format!("status {status}, body {body}")
}

/// Percent-encodes a value interpolated into a path, keeping only unreserved characters (RFC 3986).
pub fn encode_path_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes a percent-encoded path segment, as a server reads one. Invalid escapes are kept as they are.
pub fn decode_path_segment(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reserved_and_non_ascii() {
        assert_eq!(encode_path_segment("a-b_c"), "a-b_c");
        assert_eq!(encode_path_segment("a/b é"), "a%2Fb%20%C3%A9");
    }

    #[test]
    fn a_request_the_service_sends_is_read_and_answered() {
        let http = Http::new();
        let raw = b"POST /events HTTP/1.1\r\nHost: hooks.test\r\nContent-Length: 2\r\n\r\nhi";
        assert_eq!(http.request_end(&raw[..raw.len() - 1], false), None);
        assert_eq!(http.request_end(raw, false), Some(raw.len()));
        let fields = http.decode_request(raw).unwrap();
        assert_eq!(fields[1], ("path".into(), Value::Text("/events".into())));
        assert_eq!(fields[3], ("body".into(), Value::Text("hi".into())));
        assert_eq!(
            http.encode_answer(&[("status".into(), Arg::Integer(204))]),
            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
    }

    #[test]
    fn headers_are_lowercase_and_joined() {
        let h = headers(&[
            ("Set-Cookie".into(), "a".into()),
            ("set-cookie".into(), "b".into()),
        ]);
        assert_eq!(h.to_string(), r#"{"set-cookie":"a, b"}"#);
    }

    #[test]
    fn a_json_body_has_a_content_type() {
        let Encoded::Bytes(raw) = Http::new().encode(
            &[
                ("METHOD".into(), Arg::Word("POST".into())),
                ("path".into(), Arg::Text("/a".into())),
                ("body".into(), Arg::Json(serde_json::json!({"x": 1}))),
            ],
            &Settings::default(),
        ) else {
            panic!()
        };
        let raw = String::from_utf8(raw).unwrap();
        assert!(raw.contains("Content-Type: application/json\r\n"), "{raw}");
        assert!(raw.ends_with("\r\n\r\n{\"x\":1}"), "{raw}");
    }
}
