//! The events an API Gateway WebSocket API invokes a function with through a Lambda proxy integration
//! (ADR 0048): one for `$connect`, one for each message, and one for `$disconnect`.

use serde_json::{Map, Value, json};

use crate::base64;
use crate::url::{clf_time, percent_decode};

/// What every event of a connection says about it.
pub struct Connection<'a> {
    pub id: &'a str,
    pub api_id: &'a str,
    pub stage: &'a str,
    pub domain: &'a str,
    pub connected_at: i64,
}

/// What one event is for.
pub enum Event<'a> {
    /// The upgrade's path and query, and its headers as the client sent them.
    Connect {
        path: &'a str,
        headers: &'a [(String, String)],
    },
    /// A message, as text or not, to the route its route selection expression picked.
    Message {
        route_key: &'a str,
        message_id: &'a str,
        body: &'a [u8],
        text: bool,
    },
    /// The connection's end, with its WebSocket close code and reason.
    Disconnect { status: u16, reason: &'a str },
}

/// The event, with `requestContext` and what the kind of event adds: `headers`, `multiValueHeaders` and
/// the query on `$connect`; `body` and `isBase64Encoded` on a message; and `disconnectStatusCode` and
/// `disconnectReason` on `$disconnect`.
pub fn event(c: &Connection, e: &Event, request_id: &str, now_ms: i64) -> Value {
    let (route_key, event_type) = match e {
        Event::Connect { .. } => ("$connect", "CONNECT"),
        Event::Message { route_key, .. } => (*route_key, "MESSAGE"),
        Event::Disconnect { .. } => ("$disconnect", "DISCONNECT"),
    };
    let mut context = json!({
        "routeKey": route_key,
        "eventType": event_type,
        "extendedRequestId": request_id,
        "requestTime": clf_time(now_ms),
        "messageDirection": "IN",
        "stage": c.stage,
        "connectedAt": c.connected_at,
        "requestTimeEpoch": now_ms,
        "identity": {"sourceIp": "127.0.0.1"},
        "requestId": request_id,
        "domainName": c.domain,
        "connectionId": c.id,
        "apiId": c.api_id,
    });
    match e {
        Event::Connect { path, headers } => {
            let query = path.split_once('?').map_or("", |(_, q)| q);
            let (mut single, mut multi) = (Map::new(), Map::new());
            for (name, value) in headers.iter() {
                single.insert(name.clone(), Value::from(value.as_str()));
                match multi.get_mut(name) {
                    Some(Value::Array(values)) => values.push(Value::from(value.as_str())),
                    _ => {
                        multi.insert(name.clone(), json!([value]));
                    }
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
            let mut event = json!({
                "headers": single,
                "multiValueHeaders": multi,
                "requestContext": context,
                "isBase64Encoded": false,
            });
            if !params.is_empty() {
                event["queryStringParameters"] = Value::Object(params);
                event["multiValueQueryStringParameters"] = Value::Object(multi_params);
            }
            event
        }
        Event::Message {
            message_id,
            body,
            text,
            ..
        } => {
            context["messageId"] = Value::from(*message_id);
            let (body, encoded) = if *text {
                (String::from_utf8_lossy(body).into_owned(), false)
            } else {
                (base64::encode(body), true)
            };
            json!({
                "requestContext": context,
                "body": body,
                "isBase64Encoded": encoded,
            })
        }
        Event::Disconnect { status, reason } => {
            context["disconnectStatusCode"] = Value::from(*status);
            context["disconnectReason"] = Value::from(*reason);
            json!({
                "headers": {"Host": c.domain},
                "multiValueHeaders": {"Host": [c.domain]},
                "requestContext": context,
                "isBase64Encoded": false,
            })
        }
    }
}

/// What a function's response to `$connect` asks for: its status, `200` when it gives none, as API Gateway
/// accepts a connection whose function returns nothing, and the headers it adds to the upgrade's answer,
/// such as the subprotocol it chose.
pub fn connect_response(raw: &[u8]) -> (u16, Vec<(String, String)>) {
    match crate::rest::response(raw) {
        Some((status, headers, _)) => (status, headers),
        None => (200, Vec::new()),
    }
}

/// What a route response sends the client for a function's response: the `body` of a proxy response, or
/// the response itself when it is not one.
pub fn route_response(raw: &[u8]) -> Vec<u8> {
    match crate::rest::response(raw) {
        Some((_, _, body)) => body,
        None => raw.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connection() -> Connection<'static> {
        Connection {
            id: "c-1",
            api_id: "ws",
            stage: "default",
            domain: "ws.execute-api.test",
            connected_at: 1_893_456_000_000,
        }
    }

    #[test]
    fn a_connect_has_the_upgrade_s_headers_and_query() {
        let headers = vec![(
            "Sec-WebSocket-Protocol".to_string(),
            "graphql-transport-ws".to_string(),
        )];
        let e = event(
            &connection(),
            &Event::Connect {
                path: "/?token=a%20b",
                headers: &headers,
            },
            "r-1",
            1_893_456_000_000,
        );
        assert_eq!(e["requestContext"]["routeKey"], "$connect");
        assert_eq!(e["requestContext"]["eventType"], "CONNECT");
        assert_eq!(e["requestContext"]["connectionId"], "c-1");
        assert_eq!(
            e["headers"]["Sec-WebSocket-Protocol"],
            "graphql-transport-ws"
        );
        assert_eq!(e["queryStringParameters"]["token"], "a b");
        assert!(e.get("body").is_none());
    }

    #[test]
    fn a_message_has_its_body_and_a_disconnect_its_code() {
        let m = event(
            &connection(),
            &Event::Message {
                route_key: "$default",
                message_id: "m-1",
                body: b"{}",
                text: true,
            },
            "r-2",
            0,
        );
        assert_eq!(m["requestContext"]["eventType"], "MESSAGE");
        assert_eq!(m["requestContext"]["messageId"], "m-1");
        assert_eq!(m["body"], "{}");
        assert_eq!(m["isBase64Encoded"], false);
        let d = event(
            &connection(),
            &Event::Disconnect {
                status: 1001,
                reason: "Going away",
            },
            "r-3",
            0,
        );
        assert_eq!(d["requestContext"]["disconnectStatusCode"], 1001);
        assert_eq!(d["requestContext"]["routeKey"], "$disconnect");
    }

    #[test]
    fn a_connect_without_a_status_is_accepted() {
        assert_eq!(connect_response(b"null"), (200, Vec::new()));
        assert_eq!(connect_response(br#"{"statusCode": 401}"#).0, 401);
        assert_eq!(
            route_response(br#"{"statusCode": 200, "body": "hi"}"#),
            b"hi"
        );
        assert_eq!(
            route_response(br#"{"type": "connection_ack"}"#),
            br#"{"type": "connection_ack"}"#
        );
    }
}
