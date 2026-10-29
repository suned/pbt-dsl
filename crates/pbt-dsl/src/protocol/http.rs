//! The `http` protocol: `request http <METHOD> "<path>" on <port> [with body <expr>]`, and the response
//! fields `status` (an integer) and `body` (text, or JSON matched against a pattern).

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

/// Sends a request and returns the response's fields, or why there is no response.
pub fn perform(
    stream: &mut dyn pbt_http::ReadWrite,
    method: &str,
    path: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> Result<Vec<(&'static str, Value)>, String> {
    let response =
        pbt_http::request(stream, method, path, body, content_type).map_err(|e| e.to_string())?;
    Ok(vec![
        ("status", Value::Num(i64::from(response.status))),
        ("body", Value::Text(response.body)),
    ])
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
