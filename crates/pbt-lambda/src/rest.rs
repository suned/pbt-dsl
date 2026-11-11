//! Payload format 1.0, as an API Gateway REST API invokes a function through a Lambda proxy integration and
//! reads its response (ADR 0048).

use serde_json::{Map, Value, json};

use crate::base64;
use crate::url::{clf_time, percent_decode};

/// A request a REST API's route passes to its function.
pub struct RestRequest<'a> {
    pub method: &'a str,
    /// The path and query, as the client sent them.
    pub path: &'a str,
    /// The headers as the client sent them, in order.
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    /// The route's resource path, such as `/{proxy+}`, and the values of its parameters.
    pub resource: &'a str,
    pub path_parameters: &'a [(String, String)],
    pub stage: &'a str,
    pub request_id: &'a str,
    pub api_id: &'a str,
    pub account: &'a str,
    pub domain: &'a str,
    pub now_ms: i64,
    /// An authorizer's claims, each as text, behind a Cognito authorizer.
    pub claims: Option<&'a Map<String, Value>>,
}

/// The event: `resource`, `path`, `httpMethod`, `headers` with the names as sent and each one's last value,
/// `multiValueHeaders`, the query's parameters both ways, `pathParameters`, `stageVariables`,
/// `requestContext`, `body` and `isBase64Encoded`.
pub fn event(r: &RestRequest) -> Value {
    let (path, query) = r.path.split_once('?').unwrap_or((r.path, ""));
    let mut headers: Map<String, Value> = Map::new();
    let mut multi: Map<String, Value> = Map::new();
    let mut add = |name: &str, value: &str| {
        // A name keeps the case it was first sent in.
        let key = headers
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .cloned()
            .unwrap_or_else(|| name.to_string());
        headers.insert(key.clone(), Value::from(value));
        match multi.get_mut(&key) {
            Some(Value::Array(values)) => values.push(Value::from(value)),
            _ => {
                multi.insert(key, json!([value]));
            }
        }
    };
    for (name, value) in r.headers {
        add(name, value);
    }
    for (name, value) in [
        ("X-Forwarded-For", "127.0.0.1"),
        ("X-Forwarded-Port", "443"),
        ("X-Forwarded-Proto", "https"),
    ] {
        if !r.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            add(name, value);
        }
    }
    let (mut params, mut multi_params) = (Map::new(), Map::new());
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (percent_decode(k), percent_decode(v));
        params.insert(k.clone(), Value::from(v.clone()));
        match multi_params.get_mut(&k) {
            Some(Value::Array(values)) => values.push(Value::from(v)),
            _ => {
                multi_params.insert(k, json!([v]));
            }
        }
    }
    let or_null = |m: Map<String, Value>| {
        if m.is_empty() {
            Value::Null
        } else {
            Value::Object(m)
        }
    };
    let path_parameters: Map<String, Value> = r
        .path_parameters
        .iter()
        .map(|(k, v)| (k.clone(), Value::from(v.as_str())))
        .collect();
    let user_agent = r
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("user-agent"))
        .map(|(_, v)| Value::from(v.as_str()))
        .unwrap_or(Value::Null);
    let mut context = json!({
        "resourceId": resource_id(r.resource),
        "resourcePath": r.resource,
        "httpMethod": r.method,
        "extendedRequestId": r.request_id,
        "requestTime": clf_time(r.now_ms),
        "path": path,
        "accountId": r.account,
        "protocol": "HTTP/1.1",
        "stage": r.stage,
        "domainPrefix": r.domain.split('.').next().unwrap_or(r.domain),
        "requestTimeEpoch": r.now_ms,
        "requestId": r.request_id,
        "identity": {
            "cognitoIdentityPoolId": null,
            "accountId": null,
            "cognitoIdentityId": null,
            "caller": null,
            "sourceIp": "127.0.0.1",
            "principalOrgId": null,
            "accessKey": null,
            "cognitoAuthenticationType": null,
            "cognitoAuthenticationProvider": null,
            "userArn": null,
            "userAgent": user_agent,
            "user": null,
        },
        "domainName": r.domain,
        "apiId": r.api_id,
    });
    if let Some(claims) = r.claims {
        context["authorizer"] = json!({"claims": claims});
    }
    let body = if r.body.is_empty() {
        Value::Null
    } else {
        Value::from(String::from_utf8_lossy(r.body).into_owned())
    };
    json!({
        "resource": r.resource,
        "path": path,
        "httpMethod": r.method,
        "headers": or_null(headers),
        "multiValueHeaders": or_null(multi),
        "queryStringParameters": or_null(params),
        "multiValueQueryStringParameters": or_null(multi_params),
        "pathParameters": or_null(path_parameters),
        "stageVariables": null,
        "requestContext": context,
        "body": body,
        "isBase64Encoded": false,
    })
}

/// A resource's id, as API Gateway gives each resource one: made from its path.
fn resource_id(resource: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in resource.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..6)
        .map(|i| ALPHABET[((h >> (i * 6)) % 36) as usize] as char)
        .collect()
}

/// An HTTP response: its status, headers and body.
pub type Response = (u16, Vec<(String, String)>, Vec<u8>);

/// The status, headers and body a function's response asks for, or `None` if API Gateway cannot read it:
/// it is not a JSON object with an integer `statusCode`, its `body` is not text, or it says the body is
/// base64 and it is not.
pub fn response(raw: &[u8]) -> Option<Response> {
    let value: Value = serde_json::from_slice(raw).ok()?;
    let o = value.as_object()?;
    let status = o
        .get("statusCode")?
        .as_u64()
        .and_then(|s| u16::try_from(s).ok())?;
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(Value::Object(multi)) = o.get("multiValueHeaders") {
        for (name, values) in multi {
            for v in values.as_array().map(Vec::as_slice).unwrap_or_default() {
                headers.push((name.clone(), text(v)));
            }
        }
    }
    if let Some(Value::Object(single)) = o.get("headers") {
        for (name, v) in single {
            if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                headers.push((name.clone(), text(v)));
            }
        }
    }
    let body = match o.get("body") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) if o.get("isBase64Encoded") == Some(&Value::Bool(true)) => {
            base64::decode(s)?
        }
        Some(Value::String(s)) => s.as_bytes().to_vec(),
        Some(_) => return None,
    };
    Some((status, headers, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request<'a>(headers: &'a [(String, String)], body: &'a [u8]) -> RestRequest<'a> {
        RestRequest {
            method: "POST",
            path: "/graphql?a=1&a=2",
            headers,
            body,
            resource: "/{proxy+}",
            path_parameters: &[],
            stage: "default",
            request_id: "r-1",
            api_id: "graphql",
            account: "000000000000",
            domain: "graphql.execute-api.test",
            now_ms: 1_893_456_000_000,
            claims: None,
        }
    }

    #[test]
    fn a_repeated_header_keeps_its_last_value_and_all_of_them() {
        let headers = vec![
            ("X-Tag".to_string(), "a".to_string()),
            ("x-tag".to_string(), "b".to_string()),
        ];
        let e = event(&request(&headers, b"{}"));
        assert_eq!(e["headers"]["X-Tag"], "b");
        assert_eq!(e["multiValueHeaders"]["X-Tag"], json!(["a", "b"]));
        assert_eq!(e["queryStringParameters"]["a"], "2");
        assert_eq!(e["multiValueQueryStringParameters"]["a"], json!(["1", "2"]));
        assert_eq!(e["path"], "/graphql");
        assert_eq!(e["body"], "{}");
        assert_eq!(e["pathParameters"], Value::Null);
        assert_eq!(e["requestContext"]["stage"], "default");
    }

    #[test]
    fn a_response_without_a_status_code_cannot_be_read() {
        assert_eq!(response(br#"{"body": "x"}"#), None);
        assert_eq!(response(b"not json"), None);
        assert_eq!(response(br#"{"statusCode": 200, "body": {"a": 1}}"#), None);
        assert_eq!(
            response(br#"{"statusCode": 201, "headers": {"A": "1"}, "body": "x"}"#),
            Some((201, vec![("A".into(), "1".into())], b"x".to_vec()))
        );
    }
}
