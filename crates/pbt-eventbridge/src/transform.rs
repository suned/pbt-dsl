//! What a target is sent (ADR 0047): the event, a constant, a part of the event chosen by a JSONPath, or an
//! input transformer's template filled with parts of the event, as AWS's targets take them.

use std::collections::BTreeMap;

use serde_json::Value as Json;

/// What a target is sent.
#[derive(Debug, Clone)]
pub enum Input {
    /// The event's envelope.
    Event,
    /// `input`: a constant JSON value.
    Constant(Json),
    /// `input_path`: the part of the event at a JSONPath.
    Path(String),
    /// `input_paths` and `input_template`.
    Template {
        paths: BTreeMap<String, String>,
        template: String,
    },
}

/// The names of the values AWS gives every template.
const PREDEFINED: &[&str] = &[
    "aws.events.rule-arn",
    "aws.events.rule-name",
    "aws.events.event.ingestion-time",
    "aws.events.event",
    "aws.events.event.json",
];

/// One step of a JSONPath.
enum Step {
    Field(String),
    Index(usize),
}

/// The steps of a JSONPath of the form AWS's targets take: `$`, then `.field`, `['field']` or `[n]`.
fn steps(path: &str) -> Result<Vec<Step>, String> {
    let wrong = || format!("`{path}` is not a JSONPath such as `$.detail.order`");
    let mut rest = path.strip_prefix('$').ok_or_else(wrong)?;
    let mut out = Vec::new();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            let end = r.find(['.', '[']).unwrap_or(r.len());
            if end == 0 {
                return Err(wrong());
            }
            out.push(Step::Field(r[..end].to_string()));
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix("['") {
            let end = r.find("']").ok_or_else(wrong)?;
            out.push(Step::Field(r[..end].to_string()));
            rest = &r[end + 2..];
        } else if let Some(r) = rest.strip_prefix('[') {
            let end = r.find(']').ok_or_else(wrong)?;
            out.push(Step::Index(r[..end].parse().map_err(|_| wrong())?));
            rest = &r[end + 1..];
        } else {
            return Err(wrong());
        }
    }
    Ok(out)
}

/// Whether `path` is a JSONPath a target accepts.
pub fn validate_path(path: &str) -> Result<(), String> {
    steps(path).map(|_| ())
}

/// Whether a template's paths and placeholders are ones AWS accepts.
pub fn validate_template(paths: &BTreeMap<String, String>, template: &str) -> Result<(), String> {
    for (name, path) in paths {
        if PREDEFINED.contains(&name.as_str()) {
            return Err(format!("`{name}` is a name AWS reserves"));
        }
        validate_path(path)?;
    }
    if template.trim().is_empty() {
        return Err("`input_template` is empty".into());
    }
    Ok(())
}

fn at<'a>(event: &'a Json, path: &str) -> Option<&'a Json> {
    let mut v = event;
    for step in steps(path).ok()? {
        v = match step {
            Step::Field(f) => v.get(&f)?,
            Step::Index(i) => v.get(i)?,
        };
    }
    Some(v)
}

/// Escapes text for the inside of a JSON string.
fn escaped(text: &str) -> String {
    let quoted = Json::String(text.to_string()).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

/// What `input` makes of `event`, matched by the rule `rule`, as the text the target is sent.
pub fn apply(input: &Input, event: &Json, rule: &str, rule_arn: &str) -> String {
    match input {
        Input::Event => event.to_string(),
        Input::Constant(v) => v.to_string(),
        Input::Path(p) => at(event, p).cloned().unwrap_or(Json::Null).to_string(),
        Input::Template { paths, template } => fill(paths, template, event, rule, rule_arn),
    }
}

fn fill(
    paths: &BTreeMap<String, String>,
    template: &str,
    event: &Json,
    rule: &str,
    rule_arn: &str,
) -> String {
    let value = |name: &str| -> Option<Json> {
        match name {
            "aws.events.rule-name" => Some(Json::String(rule.to_string())),
            "aws.events.rule-arn" => Some(Json::String(rule_arn.to_string())),
            "aws.events.event.ingestion-time" => event.get("time").cloned(),
            "aws.events.event" | "aws.events.event.json" => Some(event.clone()),
            _ => paths
                .get(name)
                .map(|p| at(event, p).cloned().unwrap_or(Json::Null)),
        }
    };
    // In a template that is JSON, a value is inserted as JSON, and inside a string as text; in any other
    // template, text is inserted as it is.
    let json = matches!(template.trim_start().chars().next(), Some('{' | '['));
    let mut out = String::new();
    let mut in_string = false;
    let mut chars = template.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '<'
            && let Some(end) = template[i + 1..].find('>')
            && let name = &template[i + 1..i + 1 + end]
            && let Some(v) = value(name)
        {
            out.push_str(&match (json, in_string, &v) {
                (_, true, Json::String(s)) => escaped(s),
                (_, true, other) => escaped(&other.to_string()),
                (false, false, Json::String(s)) => s.clone(),
                (_, false, other) => other.to_string(),
            });
            while chars.peek().is_some_and(|(j, _)| *j <= i + 1 + end) {
                chars.next();
            }
            continue;
        }
        if json && c == '"' {
            in_string = !in_string;
        }
        if json && in_string && c == '\\' {
            out.push(c);
            if let Some((_, next)) = chars.next() {
                out.push(next);
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event() -> Json {
        json!({"id": "e1", "time": "2030-01-01T00:00:00Z", "detail": {"order": "o1", "items": [{"n": 2}]}})
    }

    #[test]
    fn paths() {
        let e = event();
        assert_eq!(
            apply(&Input::Path("$.detail.order".into()), &e, "r", "a"),
            "\"o1\""
        );
        assert_eq!(
            apply(&Input::Path("$.detail.items[0]['n']".into()), &e, "r", "a"),
            "2"
        );
        assert_eq!(apply(&Input::Path("$".into()), &e, "r", "a"), e.to_string());
        assert!(validate_path("detail").is_err());
    }

    #[test]
    fn templates() {
        let paths = BTreeMap::from([
            ("order".to_string(), "$.detail.order".to_string()),
            ("items".to_string(), "$.detail.items".to_string()),
        ]);
        let e = event();
        let t = |template: &str| {
            apply(
                &Input::Template {
                    paths: paths.clone(),
                    template: template.into(),
                },
                &e,
                "parcels",
                "arn",
            )
        };
        assert_eq!(
            t(r#"{"order": <order>, "items": <items>}"#),
            r#"{"order": "o1", "items": [{"n":2}]}"#
        );
        assert_eq!(
            t(r#"{"text": "order <order> by <aws.events.rule-name>"}"#),
            r#"{"text": "order o1 by parcels"}"#
        );
        assert_eq!(t("Order <order> arrived"), "Order o1 arrived");
        assert_eq!(t(r#"{"missing": <nothing>}"#), r#"{"missing": <nothing>}"#);
    }
}
