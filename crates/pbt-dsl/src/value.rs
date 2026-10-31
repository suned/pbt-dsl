//! Values the model holds and requests carry.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::Value as Json;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value {
    Bool(bool),
    Num(i64),
    Text(String),
    Map(BTreeMap<Value, Value>),
    Set(BTreeSet<Value>),
    /// An amount of time, in milliseconds (ADR 0020).
    Duration(i64),
    /// An instant, in milliseconds since the Unix epoch (ADR 0020).
    Time(i64),
    /// A JSON array (ADR 0028).
    List(Vec<Value>),
    /// A JSON object. The order of its fields does not matter.
    Object(BTreeMap<String, Value>),
    Null,
    /// The number `n + 0.5`: a number with a fraction, which only `invalid` draws, to send where an integer
    /// belongs (ADR 0028).
    Fraction(i64),
    /// An open subscription, or one that was, by what its protocol calls it and the order it was opened in
    /// within the test case (ADR 0034). It has no form on the wire.
    Handle(String, u32),
}

impl Value {
    /// The value as it appears inside a string's `{…}`: text without quotes.
    pub fn to_text(&self) -> String {
        match self {
            Value::Text(s) => s.clone(),
            other => other.to_string(),
        }
    }

    /// The value as JSON. Maps, sets, durations and times have no form of their own on the wire; the
    /// checker keeps them out of JSON.
    pub fn to_json(&self) -> Json {
        match self {
            Value::Bool(b) => Json::Bool(*b),
            Value::Num(n) => Json::from(*n),
            Value::Text(s) => Json::String(s.clone()),
            Value::Null => Json::Null,
            Value::Fraction(n) => {
                serde_json::Number::from_f64(*n as f64 + 0.5).map_or(Json::Null, Json::Number)
            }
            Value::List(items) => Json::Array(items.iter().map(Value::to_json).collect()),
            Value::Object(fields) => Json::Object(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_json()))
                    .collect(),
            ),
            other => unreachable!("checked: {other} has no JSON form"),
        }
    }

    /// The name of the value's JSON type, for messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Bool(_) => "boolean",
            Value::Num(_) => "integer",
            Value::Fraction(_) => "number",
            Value::Text(_) => "text",
            Value::Null => "null",
            Value::List(_) => "list",
            Value::Object(_) | Value::Map(_) => "object",
            Value::Set(_) => "set",
            Value::Duration(_) => "duration",
            Value::Time(_) => "time",
            Value::Handle(kind, _) => match kind.as_str() {
                "subscription" => "subscription",
                _ => "handle",
            },
        }
    }
}

/// How a value is shown in reports: text in quotes, with escapes.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(b) => write!(f, "{b}"),
            Value::Num(n) => write!(f, "{n}"),
            Value::Text(s) => write!(f, "{s:?}"),
            Value::Map(m) => {
                write!(f, "{{")?;
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                write!(f, "}}")
            }
            Value::Set(s) => {
                write!(f, "{{")?;
                for (i, v) in s.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "}}")
            }
            Value::Duration(ms) => write!(f, "{}", duration(*ms)),
            Value::Time(ms) => write!(f, "{}", time(*ms)),
            Value::Handle(kind, n) => write!(f, "{kind}#{n}"),
            Value::List(_) | Value::Object(_) | Value::Null | Value::Fraction(_) => {
                write!(f, "{}", self.to_json())
            }
        }
    }
}

/// A duration as the language writes it, in the largest unit that keeps it whole: `90s`, `2h`, `1500ms`.
pub fn duration(ms: i64) -> String {
    for (unit, size) in [("h", 3_600_000), ("m", 60_000), ("s", 1_000)] {
        if ms != 0 && ms % size == 0 {
            return format!("{}{unit}", ms / size);
        }
    }
    format!("{ms}ms")
}

/// A time in UTC, as ISO 8601: `2030-01-01T00:00:05Z`, with milliseconds only when there are any.
pub fn time(ms: i64) -> String {
    let (secs, millis) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (h, m, s) = (rest / 3600, rest / 60 % 60, rest % 60);
    let frac = if millis == 0 {
        String::new()
    } else {
        format!(".{millis:03}")
    };
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}{frac}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_use_the_largest_whole_unit() {
        assert_eq!(duration(0), "0ms");
        assert_eq!(duration(1_000), "1s");
        assert_eq!(duration(90_000), "90s");
        assert_eq!(duration(7_200_000), "2h");
        assert_eq!(duration(1_500), "1500ms");
        assert_eq!(duration(-60_000), "-1m");
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(time(0), "1970-01-01T00:00:00Z");
        assert_eq!(time(1_893_456_000_000), "2030-01-01T00:00:00Z");
        assert_eq!(time(951_782_400_000 + 1), "2000-02-29T00:00:00.001Z");
        assert_eq!(time(-1_000), "1969-12-31T23:59:59Z");
    }
}
