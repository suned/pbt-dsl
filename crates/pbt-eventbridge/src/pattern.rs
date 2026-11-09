//! EventBridge's event patterns (ADR 0047), as AWS documents them: a pattern is a JSON object whose leaves
//! are lists of matchers. A list matches a field when any of its matchers does, and a field whose value is
//! an array matches when any element does. A field the event lacks matches only `{"exists": false}`.

use std::net::Ipv4Addr;

use serde_json::{Map, Value as Json};

/// Whether `pattern` is one EventBridge accepts, and why not.
pub fn validate(pattern: &Json) -> Result<(), String> {
    match pattern {
        Json::Object(fields) if !fields.is_empty() => object(fields, "the pattern"),
        Json::Object(_) => Err("a pattern needs at least one field".into()),
        _ => Err("a pattern is a JSON object, such as `{\"source\": [\"shop.orders\"]}`".into()),
    }
}

fn object(fields: &Map<String, Json>, path: &str) -> Result<(), String> {
    for (key, value) in fields {
        let here = format!("{path} at `{key}`");
        if key == "$or" {
            let Json::Array(alternatives) = value else {
                return Err(format!("{here} is a list of patterns"));
            };
            if alternatives.len() < 2 {
                return Err(format!("{here} needs at least two patterns"));
            }
            for a in alternatives {
                match a {
                    Json::Object(f) if !f.is_empty() => object(f, &here)?,
                    _ => return Err(format!("{here} is a list of patterns, each an object")),
                }
            }
            continue;
        }
        match value {
            Json::Object(f) if !f.is_empty() => object(f, &here)?,
            Json::Array(matchers) if !matchers.is_empty() => {
                for m in matchers {
                    matcher(m).map_err(|e| format!("{here}: {e}"))?;
                }
            }
            Json::Array(_) => return Err(format!("{here} needs at least one value to match")),
            _ => {
                return Err(format!(
                    "{here} is a list of values to match, such as `[\"a\"]`, or a pattern for the fields inside it"
                ));
            }
        }
    }
    Ok(())
}

fn text_or_ignore_case(v: &Json, op: &str) -> Result<(), String> {
    match v {
        Json::String(_) => Ok(()),
        Json::Object(o)
            if o.len() == 1 && matches!(o.get("equals-ignore-case"), Some(Json::String(_))) =>
        {
            Ok(())
        }
        _ => Err(format!(
            "`{op}` takes text, or `{{\"equals-ignore-case\": <text>}}`"
        )),
    }
}

fn matcher(m: &Json) -> Result<(), String> {
    let Json::Object(o) = m else {
        // A literal: text, a number, a boolean or null.
        return match m {
            Json::Array(_) => Err("a list inside a list of values".into()),
            _ => Ok(()),
        };
    };
    let mut entries = o.iter();
    let (Some((op, v)), None) = (entries.next(), entries.next()) else {
        return Err("a matcher has exactly one operator, such as `{\"prefix\": \"a\"}`".into());
    };
    match op.as_str() {
        "prefix" | "suffix" => text_or_ignore_case(v, op),
        "equals-ignore-case" | "wildcard" => match v {
            Json::String(_) => Ok(()),
            _ => Err(format!("`{op}` takes text")),
        },
        "exists" => match v {
            Json::Bool(_) => Ok(()),
            _ => Err("`exists` takes `true` or `false`".into()),
        },
        "cidr" => match v.as_str().map(cidr) {
            Some(Some(_)) => Ok(()),
            _ => Err("`cidr` takes an IPv4 range, such as `\"10.0.0.0/24\"`".into()),
        },
        "numeric" => numeric(v),
        "anything-but" => match v {
            Json::Array(items) if !items.is_empty() => {
                let texts = items.iter().all(Json::is_string);
                let numbers = items.iter().all(Json::is_number);
                if texts || numbers {
                    Ok(())
                } else {
                    Err("`anything-but` takes a list of texts or a list of numbers".into())
                }
            }
            Json::Object(inner) if inner.len() == 1 => {
                let (op, v) = inner.iter().next().expect("one entry");
                let texts = match v {
                    Json::String(_) => true,
                    Json::Array(items) => !items.is_empty() && items.iter().all(Json::is_string),
                    _ => false,
                };
                if ["prefix", "suffix", "wildcard", "equals-ignore-case"].contains(&op.as_str())
                    && texts
                {
                    Ok(())
                } else {
                    Err(
                        "`anything-but` takes a value, a list of values, or `prefix`, `suffix`, `wildcard` or `equals-ignore-case` with text"
                            .into(),
                    )
                }
            }
            Json::String(_) | Json::Number(_) | Json::Bool(_) | Json::Null => Ok(()),
            _ => Err("`anything-but` takes a value or a list of values".into()),
        },
        other => Err(format!(
            "`{other}` is not an operator of EventBridge's patterns; they are `prefix`, `suffix`, `equals-ignore-case`, `wildcard`, `anything-but`, `numeric`, `exists` and `cidr`"
        )),
    }
}

fn numeric(v: &Json) -> Result<(), String> {
    let wrong = || {
        Err::<(), String>(
            "`numeric` takes one or two comparisons, such as `[\">=\", 100]` or `[\">\", 0, \"<=\", 5]`"
                .into(),
        )
    };
    let Json::Array(items) = v else {
        return wrong();
    };
    if items.len() != 2 && items.len() != 4 {
        return wrong();
    }
    let mut ops = Vec::new();
    for pair in items.chunks(2) {
        match (&pair[0], &pair[1]) {
            (Json::String(op), Json::Number(_))
                if ["=", "<", "<=", ">", ">="].contains(&op.as_str()) =>
            {
                ops.push(op.as_str());
            }
            _ => return wrong(),
        }
    }
    if let [low, high] = ops.as_slice()
        && !(low.starts_with('>') && high.starts_with('<'))
    {
        return Err(
            "a range in `numeric` is a lower bound (`>` or `>=`) then an upper bound (`<` or `<=`)"
                .into(),
        );
    }
    Ok(())
}

/// Whether `pattern`, which `validate` accepted, matches `event`.
pub fn matches(pattern: &Json, event: &Json) -> bool {
    match pattern {
        Json::Object(fields) => object_matches(fields, Some(event)),
        _ => false,
    }
}

fn object_matches(fields: &Map<String, Json>, value: Option<&Json>) -> bool {
    fields.iter().all(|(key, p)| {
        if key == "$or" {
            return p.as_array().is_some_and(|alternatives| {
                alternatives
                    .iter()
                    .any(|a| a.as_object().is_some_and(|a| object_matches(a, value)))
            });
        }
        let field = value.and_then(Json::as_object).and_then(|o| o.get(key));
        match p {
            Json::Object(inner) => object_matches(inner, field),
            Json::Array(matchers) => field_matches(matchers, field),
            _ => false,
        }
    })
}

fn field_matches(matchers: &[Json], field: Option<&Json>) -> bool {
    match field {
        None => matchers
            .iter()
            .any(|m| m.get("exists") == Some(&Json::Bool(false))),
        Some(Json::Array(items)) => {
            matchers
                .iter()
                .any(|m| m.get("exists") == Some(&Json::Bool(true)))
                || items
                    .iter()
                    .any(|item| matchers.iter().any(|m| one(m, item)))
        }
        Some(v) => matchers.iter().any(|m| one(m, v)),
    }
}

fn equal(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

/// Whether `text` matches the text form `p` of `prefix` or `suffix`, by `f`.
fn text_test(p: &Json, text: &str, f: fn(&str, &str) -> bool) -> bool {
    match p {
        Json::String(s) => f(text, s),
        Json::Object(o) => o
            .get("equals-ignore-case")
            .and_then(Json::as_str)
            .is_some_and(|s| f(&text.to_lowercase(), &s.to_lowercase())),
        _ => false,
    }
}

fn wildcard(pattern: &str, text: &str) -> bool {
    // `*` matches any characters, `\*` a star.
    let mut parts: Vec<String> = vec![String::new()];
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'*') => {
                chars.next();
                parts.last_mut().expect("a part").push('*');
            }
            '*' => parts.push(String::new()),
            c => parts.last_mut().expect("a part").push(c),
        }
    }
    if parts.len() == 1 {
        return parts[0] == text;
    }
    let (first, last) = (&parts[0], &parts[parts.len() - 1]);
    if !text.starts_with(first.as_str()) || text.len() < first.len() + last.len() {
        return false;
    }
    let mut rest = &text[first.len()..text.len() - last.len()];
    if !text.ends_with(last.as_str()) {
        return false;
    }
    for middle in &parts[1..parts.len() - 1] {
        match rest.find(middle.as_str()) {
            Some(at) => rest = &rest[at + middle.len()..],
            None => return false,
        }
    }
    true
}

fn cidr(range: &str) -> Option<(u32, u32)> {
    let (addr, bits) = range.split_once('/')?;
    let addr: Ipv4Addr = addr.parse().ok()?;
    let bits: u32 = bits.parse().ok().filter(|b| *b <= 32)?;
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    };
    Some((u32::from(addr) & mask, mask))
}

fn one(m: &Json, v: &Json) -> bool {
    let Json::Object(o) = m else {
        return equal(m, v);
    };
    let Some((op, arg)) = o.iter().next() else {
        return false;
    };
    let text = v.as_str();
    match op.as_str() {
        "prefix" => text.is_some_and(|t| text_test(arg, t, |t, p| t.starts_with(p))),
        "suffix" => text.is_some_and(|t| text_test(arg, t, |t, p| t.ends_with(p))),
        "equals-ignore-case" => text
            .zip(arg.as_str())
            .is_some_and(|(t, a)| t.to_lowercase() == a.to_lowercase()),
        "wildcard" => text.zip(arg.as_str()).is_some_and(|(t, a)| wildcard(a, t)),
        "exists" => arg == &Json::Bool(true),
        "cidr" => match (
            text.and_then(|t| t.parse::<Ipv4Addr>().ok()),
            arg.as_str().and_then(cidr),
        ) {
            (Some(ip), Some((net, mask))) => u32::from(ip) & mask == net,
            _ => false,
        },
        "numeric" => {
            let (Some(n), Some(items)) = (v.as_f64(), arg.as_array()) else {
                return false;
            };
            items.chunks(2).all(|pair| {
                let bound = pair[1].as_f64().unwrap_or(f64::NAN);
                match pair[0].as_str() {
                    Some("=") => n == bound,
                    Some("<") => n < bound,
                    Some("<=") => n <= bound,
                    Some(">") => n > bound,
                    Some(">=") => n >= bound,
                    _ => false,
                }
            })
        }
        "anything-but" => match arg {
            Json::Array(items) => !items.iter().any(|i| equal(i, v)),
            Json::Object(inner) => {
                let Some((op, p)) = inner.iter().next() else {
                    return false;
                };
                let Some(t) = text else {
                    return true;
                };
                let values: Vec<&str> = match p {
                    Json::String(s) => vec![s.as_str()],
                    Json::Array(items) => items.iter().filter_map(Json::as_str).collect(),
                    _ => Vec::new(),
                };
                !values.iter().any(|p| match op.as_str() {
                    "prefix" => t.starts_with(p),
                    "suffix" => t.ends_with(p),
                    "wildcard" => wildcard(p, t),
                    "equals-ignore-case" => t.to_lowercase() == p.to_lowercase(),
                    _ => false,
                })
            }
            other => !equal(other, v),
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event() -> Json {
        json!({
            "source": "carrier.parcels",
            "detail-type": "ParcelDelivered",
            "detail": {"order": "o1", "total": 150, "tags": ["a", "b"], "ip": "10.0.1.7", "none": null},
        })
    }

    #[test]
    fn literals_prefixes_and_numbers() {
        let e = event();
        assert!(matches(
            &json!({"source": [{"prefix": "carrier."}], "detail-type": ["ParcelDelivered"]}),
            &e
        ));
        assert!(!matches(&json!({"source": ["shop.orders"]}), &e));
        assert!(matches(
            &json!({"detail": {"total": [{"numeric": [">=", 100]}]}}),
            &e
        ));
        assert!(!matches(
            &json!({"detail": {"total": [{"numeric": [">", 0, "<", 100]}]}}),
            &e
        ));
        assert!(matches(&json!({"detail": {"total": [150.0]}}), &e));
    }

    #[test]
    fn arrays_missing_fields_and_exists() {
        let e = event();
        assert!(matches(&json!({"detail": {"tags": ["b"]}}), &e));
        assert!(!matches(&json!({"detail": {"email": ["x"]}}), &e));
        assert!(matches(
            &json!({"detail": {"email": [{"exists": false}]}}),
            &e
        ));
        assert!(!matches(
            &json!({"detail": {"order": [{"exists": false}]}}),
            &e
        ));
        assert!(matches(&json!({"detail": {"none": [null]}}), &e));
        assert!(matches(
            &json!({"detail": {"none": [{"exists": true}]}}),
            &e
        ));
    }

    #[test]
    fn anything_but_wildcard_cidr_and_or() {
        let e = event();
        assert!(matches(
            &json!({"detail-type": [{"anything-but": ["OrderPlaced"]}]}),
            &e
        ));
        assert!(!matches(
            &json!({"source": [{"anything-but": {"prefix": "carrier."}}]}),
            &e
        ));
        assert!(matches(&json!({"source": [{"wildcard": "carrier.*"}]}), &e));
        assert!(!matches(&json!({"source": [{"wildcard": "*.orders"}]}), &e));
        assert!(matches(
            &json!({"detail": {"ip": [{"cidr": "10.0.0.0/16"}]}}),
            &e
        ));
        assert!(matches(
            &json!({"$or": [{"source": ["x"]}, {"detail": {"order": ["o1"]}}]}),
            &e
        ));
        assert!(matches(
            &json!({"source": [{"prefix": {"equals-ignore-case": "CARRIER."}}]}),
            &e
        ));
    }

    #[test]
    fn invalid_patterns() {
        assert!(validate(&json!({"source": "shop"})).is_err());
        assert!(validate(&json!({"source": [{"prefixx": "a"}]})).is_err());
        assert!(validate(&json!({"n": [{"numeric": ["<", 5, ">", 1]}]})).is_err());
        assert!(validate(&json!({"$or": [{"a": ["b"]}]})).is_err());
        assert!(
            validate(
                &json!({"source": [{"prefix": "a"}], "detail": {"n": [{"numeric": [">=", 1]}]}})
            )
            .is_ok()
        );
    }
}
