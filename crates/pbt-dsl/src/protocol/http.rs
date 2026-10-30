//! The `http` protocol: `request http <METHOD> "<path>" on <port> [with body <expr>]`, and the response
//! fields `status` (an integer) and `body` (text, or JSON matched against a pattern).

use std::io::{self, Read, Write};
use std::time::Instant;

use super::FieldType;
use crate::diag::Diagnostic;
use crate::parser::Parser;
use crate::syntax::{Ident, RequestForm};
use crate::value::Value;

pub const FIELDS: &[(&str, FieldType)] =
    &[("status", FieldType::Integer), ("body", FieldType::Body)];

pub(crate) const METHODS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// Parses what follows `request http`.
pub(crate) fn parse(p: &mut Parser) -> Result<(RequestForm, Ident), Diagnostic> {
    let method = match &p.peek().tok {
        crate::lexer::Tok::Ident(w) if METHODS.contains(&w.as_str()) => p.ident("a method")?,
        _ => {
            return Err(p.unexpected(&format!("an HTTP method ({})", METHODS.join(", "))));
        }
    };
    let path = p.expr()?;
    p.expect_word("on")?;
    let port = p.ident("a port name")?;
    let body = if p.is_word("with") {
        p.expect_word("with")?;
        p.expect_word("body")?;
        Some(p.expr()?)
    } else {
        None
    };
    Ok((RequestForm::Http { method, path, body }, port))
}

/// Sends a request and returns the response's fields, or why there is no response. Every read and write
/// fails once `deadline` has passed (ADR 0024).
pub fn perform(
    stream: &mut dyn pbt_runner::Stream,
    method: &str,
    path: &str,
    body: Option<&str>,
    content_type: Option<&str>,
    deadline: Instant,
) -> Result<Vec<(&'static str, Value)>, String> {
    let mut stream = Deadline { stream, deadline };
    let response = pbt_http::request(&mut stream, method, path, body, content_type)
        .map_err(|e| e.to_string())?;
    Ok(vec![
        ("status", Value::Num(i64::from(response.status))),
        ("body", Value::Text(response.body)),
    ])
}

/// A stream whose reads and writes wait no later than `deadline`.
struct Deadline<'a> {
    stream: &'a mut dyn pbt_runner::Stream,
    deadline: Instant,
}

impl Deadline<'_> {
    /// Limits the next read or write to the time left.
    fn limit(&mut self) -> io::Result<()> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the time for the response has passed",
            ));
        }
        self.stream.set_timeout(Some(left))
    }
}

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.limit()?;
        self.stream.read(buf)
    }
}

impl Write for Deadline<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.limit()?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reserved_and_non_ascii() {
        assert_eq!(encode_path_segment("a-b_c"), "a-b_c");
        assert_eq!(encode_path_segment("a/b é"), "a%2Fb%20%C3%A9");
    }
}
