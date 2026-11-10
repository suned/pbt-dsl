//! Payload format 2.0 as an API Gateway HTTP API invokes a function (ADR 0048): a function URL's event, with
//! the route's key and path parameters, the API's stage and id, and a JWT authorizer's claims.

use serde_json::{Map, Value};

/// A JWT authorizer's claims, each as text, and the access token's scopes.
pub type Jwt<'a> = (&'a Map<String, Value>, Option<Vec<String>>);

/// A request an HTTP API's route passes to its function.
pub struct HttpRequest<'a> {
    pub method: &'a str,
    /// The path and query, as the client sent them.
    pub path: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    /// The route's key, such as `GET /users/{id}` or `$default`, and its parameters' values.
    pub route_key: &'a str,
    pub path_parameters: &'a [(String, String)],
    pub stage: &'a str,
    pub request_id: &'a str,
    pub api_id: &'a str,
    pub account: &'a str,
    pub domain: &'a str,
    pub now_ms: i64,
    pub jwt: Option<Jwt<'a>>,
}

/// The event: a function URL's, with `routeKey`, `pathParameters`, and `requestContext`'s `routeKey`,
/// `stage`, `apiId`, `accountId` and, behind a JWT authorizer, `authorizer.jwt`.
pub fn event(r: &HttpRequest) -> Value {
    let request = pbt_http::Request {
        method: r.method.to_string(),
        path: r.path.to_string(),
        headers: r.headers.to_vec(),
        body: r.body.to_vec(),
    };
    let mut event = crate::url::event(&request, r.request_id, r.now_ms, r.domain);
    event["routeKey"] = Value::from(r.route_key);
    if !r.path_parameters.is_empty() {
        event["pathParameters"] = Value::Object(
            r.path_parameters
                .iter()
                .map(|(k, v)| (k.clone(), Value::from(v.as_str())))
                .collect(),
        );
    }
    let context = &mut event["requestContext"];
    context["routeKey"] = Value::from(r.route_key);
    context["stage"] = Value::from(r.stage);
    context["apiId"] = Value::from(r.api_id);
    context["accountId"] = Value::from(r.account);
    if let Some((claims, scopes)) = &r.jwt {
        context["authorizer"] = serde_json::json!({
            "jwt": {"claims": claims, "scopes": scopes},
        });
    }
    event
}

/// The status, headers and body a function's response asks for, as a function URL reads it, or `None` if
/// it cannot be read.
pub fn response(raw: &[u8]) -> Option<crate::rest::Response> {
    crate::url::read(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_http_api_s_event_has_its_route_and_claims() {
        let claims: Map<String, Value> = [("sub".to_string(), json!("u-1"))].into_iter().collect();
        let e = event(&HttpRequest {
            method: "GET",
            path: "/users/7?x=1",
            headers: &[("Authorization".into(), "Bearer t".into())],
            body: b"",
            route_key: "GET /users/{id}",
            path_parameters: &[("id".into(), "7".into())],
            stage: "$default",
            request_id: "r-1",
            api_id: "http",
            account: "000000000000",
            domain: "http.execute-api.test",
            now_ms: 1_893_456_000_000,
            jwt: Some((&claims, None)),
        });
        assert_eq!(e["version"], "2.0");
        assert_eq!(e["routeKey"], "GET /users/{id}");
        assert_eq!(e["rawPath"], "/users/7");
        assert_eq!(e["pathParameters"]["id"], "7");
        assert_eq!(e["headers"]["authorization"], "Bearer t");
        assert_eq!(e["requestContext"]["routeKey"], "GET /users/{id}");
        assert_eq!(
            e["requestContext"]["authorizer"]["jwt"]["claims"]["sub"],
            "u-1"
        );
        assert_eq!(
            e["requestContext"]["authorizer"]["jwt"]["scopes"],
            Value::Null
        );
        assert_eq!(response(br#"{"ok": true}"#).unwrap().0, 200);
        assert_eq!(response(br#"{"statusCode": "x"}"#), None);
    }
}
