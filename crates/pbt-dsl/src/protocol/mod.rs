//! Protocols: how a request is written, which response fields an `expect` can name, and how a request is
//! performed. The core language knows nothing about any protocol's fields (ADR 0012). There is one, `http`.

pub mod http;

/// The type of a response field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Integer,
    /// A body: text, or a JSON pattern (ADR 0015).
    Body,
}

/// A protocol's response fields, in the order they are shown.
pub fn fields(protocol: &str) -> &'static [(&'static str, FieldType)] {
    match protocol {
        "http" => http::FIELDS,
        _ => &[],
    }
}

/// Fields a protocol has, but that cannot be checked yet.
pub fn unsupported_fields(protocol: &str) -> &'static [&'static str] {
    match protocol {
        "http" => &["headers"],
        _ => &[],
    }
}
