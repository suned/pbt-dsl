use super::*;
use pbt_imitation::{Client, Ending, Incoming, Outgoing, WellBehaved};

const NOW: i64 = 1_893_456_000_000;

fn resource(kind: &str, name: &str, settings: Vec<(&str, Val)>) -> Resource {
    Resource {
        kind: kind.into(),
        name: name.into(),
        settings: settings
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect(),
    }
}

fn t(s: &str) -> Val {
    Val::Text(s.into())
}

fn object(fields: &[(&str, &str)]) -> Val {
    Val::Object(fields.iter().map(|(k, v)| (k.to_string(), t(v))).collect())
}

/// `notices`' REST API: the function `api` behind `ANY /` and `ANY /{proxy+}`, a mock for `OPTIONS`, and
/// CORS headers on the gateway's own 4xx and 5xx answers.
fn gateway() -> Result<Box<dyn Instance>, String> {
    let route = |name, key: &str, extra: Vec<(&'static str, Val)>| {
        let mut settings = vec![("api", t("graphql")), ("key", t(key))];
        settings.extend(extra);
        resource("route", name, settings)
    };
    ApiGateway::new().create(
        &At {
            host: "execute-api.test".into(),
            port: 80,
            secure: false,
        },
        &[],
        &[
            resource("rest_api", "graphql", vec![]),
            route("root", "ANY /", vec![("function", t("api"))]),
            route("proxy", "ANY /{proxy+}", vec![("function", t("api"))]),
            route(
                "preflight",
                "OPTIONS /{proxy+}",
                vec![
                    ("mock_status", Val::Int(204)),
                    (
                        "response_headers",
                        object(&[("Access-Control-Allow-Origin", "*")]),
                    ),
                ],
            ),
            resource(
                "gateway_response",
                "cors_4xx",
                vec![
                    ("api", t("graphql")),
                    ("type", t("DEFAULT_4XX")),
                    ("headers", object(&[("Access-Control-Allow-Origin", "*")])),
                ],
            ),
        ],
    )
}

fn request(method: &str, path: &str, body: &str) -> Request {
    Request {
        method: method.into(),
        path: path.into(),
        headers: vec![
            ("Host".into(), "graphql.execute-api.test".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body: body.as_bytes().to_vec(),
        secure: false,
        entry: Some("graphql".into()),
        client: Client::Specification,
    }
}

fn answered(h: Handled) -> Answer {
    match h {
        Handled::Answer { answer, .. } => answer,
        other => panic!("not answered: {other:?}"),
    }
}

fn header<'a>(a: &'a Answer, name: &str) -> Option<&'a str> {
    a.headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Sends `request`, and answers the invocation it asks for with `invoked`.
fn through_function(r: &Request, invoked: Invoked) -> (serde_json::Value, Answer) {
    let mut s = gateway().unwrap();
    let Handled::Invoke {
        function,
        payload,
        wait,
    } = s.handle(NOW, 7, "graphql.execute-api.test", r, &mut WellBehaved)
    else {
        panic!("not invoked")
    };
    assert_eq!((function.as_str(), wait), ("api", 29_000));
    let event: serde_json::Value = serde_json::from_slice(&payload).unwrap();
    (event, answered(s.resume(NOW, 7, invoked, &mut WellBehaved)))
}

#[test]
fn a_proxy_route_invokes_the_function_with_payload_1_0() {
    let (event, answer) = through_function(
        &request("POST", "/graphql?x=1", "{}"),
        Invoked::Response(
            br#"{"statusCode": 200, "headers": {"X-A": "1"}, "body": "{\"ok\":true}"}"#.to_vec(),
        ),
    );
    assert_eq!(event["resource"], "/{proxy+}");
    assert_eq!(event["pathParameters"]["proxy"], "graphql");
    assert_eq!(event["httpMethod"], "POST");
    assert_eq!(event["requestContext"]["stage"], "default");
    assert_eq!(
        event["requestContext"]["domainName"],
        "graphql.execute-api.test"
    );
    assert_eq!(event["queryStringParameters"]["x"], "1");
    assert_eq!(answer.status, 200);
    assert_eq!(header(&answer, "X-A"), Some("1"));
    assert_eq!(header(&answer, "Content-Type"), Some("application/json"));
    assert_eq!(body_of(&answer), json!({"ok": true}));
}

#[test]
fn a_response_without_a_status_code_is_a_bad_gateway() {
    let (_, answer) = through_function(
        &request("POST", "/graphql", "x"),
        Invoked::Response(br#"{"error": "bad request"}"#.to_vec()),
    );
    assert_eq!(answer.status, 502);
    assert_eq!(
        body_of(&answer),
        json!({"message": "Internal server error"})
    );
    // The API's gateway responses give headers to 4xx only.
    assert_eq!(header(&answer, "Access-Control-Allow-Origin"), None);
}

#[test]
fn a_function_error_and_a_late_one_are_the_gateway_s_answers() {
    let (_, error) = through_function(&request("GET", "/", ""), Invoked::Error(b"{}".to_vec()));
    assert_eq!(error.status, 502);
    let (_, late) = through_function(&request("GET", "/", ""), Invoked::Late);
    assert_eq!(late.status, 504);
    assert_eq!(
        body_of(&late),
        json!({"message": "Endpoint request timed out"})
    );
}

#[test]
fn a_mock_route_answers_without_the_function() {
    let mut s = gateway().unwrap();
    let a = answered(s.handle(
        NOW,
        0,
        "",
        &request("OPTIONS", "/graphql", ""),
        &mut WellBehaved,
    ));
    assert_eq!(a.status, 204);
    assert_eq!(header(&a, "Access-Control-Allow-Origin"), Some("*"));
    assert!(a.body.is_empty());
}

#[test]
fn a_method_no_route_takes_is_missing_a_token_with_the_4xx_headers() {
    let mut s = ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("rest_api", "graphql", vec![]),
                resource(
                    "route",
                    "health",
                    vec![
                        ("api", t("graphql")),
                        ("key", t("GET /health")),
                        ("mock_status", Val::Int(200)),
                    ],
                ),
                resource(
                    "gateway_response",
                    "cors",
                    vec![
                        ("api", t("graphql")),
                        ("type", t("DEFAULT_4XX")),
                        ("headers", object(&[("Access-Control-Allow-Origin", "*")])),
                    ],
                ),
            ],
        )
        .unwrap();
    let a = answered(s.handle(
        NOW,
        0,
        "",
        &request("POST", "/health", ""),
        &mut WellBehaved,
    ));
    assert_eq!(a.status, 403);
    assert_eq!(
        body_of(&a),
        json!({"message": "Missing Authentication Token"})
    );
    assert_eq!(header(&a, "Access-Control-Allow-Origin"), Some("*"));
    assert_eq!(
        header(&a, "x-amzn-ErrorType"),
        Some("MissingAuthenticationTokenException")
    );
}

#[test]
fn a_route_needs_one_of_a_function_and_a_mock() {
    let e = ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("rest_api", "graphql", vec![]),
                resource(
                    "route",
                    "nothing",
                    vec![("api", t("graphql")), ("key", t("GET /"))],
                ),
            ],
        )
        .unwrap_err();
    assert!(e.contains("either a `function`"), "{e}");
}

#[test]
fn the_control_plane_is_not_imitated() {
    let mut s = gateway().unwrap();
    let mut r = request("GET", "/restapis", "");
    r.entry = None;
    assert!(matches!(
        s.handle(NOW, 0, "", &r, &mut WellBehaved),
        Handled::Unsupported(_)
    ));
}

/// `notices`' WebSocket API: `socket` behind `$connect`, `$disconnect` and `$default`, and `echo` behind
/// the `echo` action, with its result sent back.
fn websocket_gateway() -> Box<dyn Instance> {
    let route = |name, key: &str, function: &str, extra: Vec<(&'static str, Val)>| {
        let mut settings = vec![("api", t("ws")), ("key", t(key)), ("function", t(function))];
        settings.extend(extra);
        resource("route", name, settings)
    };
    ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("websocket_api", "ws", vec![]),
                route("connect", "$connect", "socket", vec![]),
                route("disconnect", "$disconnect", "socket", vec![]),
                route("messages", "$default", "socket", vec![]),
                route("echo", "echo", "echo", vec![("respond", Val::Bool(true))]),
            ],
        )
        .unwrap()
}

fn upgrade() -> Request {
    let mut r = request("GET", "/", "");
    r.entry = Some("ws".into());
    r.headers = vec![
        ("Host".into(), "ws.execute-api.test".into()),
        ("Upgrade".into(), "websocket".into()),
        (
            "Sec-WebSocket-Protocol".into(),
            "graphql-transport-ws".into(),
        ),
    ];
    r
}

fn invoked(h: Handled) -> (String, serde_json::Value) {
    let Handled::Invoke {
        function, payload, ..
    } = h
    else {
        panic!("not invoked: {h:?}")
    };
    (function, serde_json::from_slice(&payload).unwrap())
}

/// A gateway with one open connection, session 1, and its id.
fn connected() -> (Box<dyn Instance>, String) {
    let mut s = websocket_gateway();
    let (function, event) = invoked(s.handle(NOW, 1, "", &upgrade(), &mut WellBehaved));
    assert_eq!(function, "socket");
    assert_eq!(event["requestContext"]["eventType"], "CONNECT");
    let connection = event["requestContext"]["connectionId"]
        .as_str()
        .unwrap()
        .to_string();
    let accepted = s.resume(
        NOW,
        1,
        Invoked::Response(
            br#"{"statusCode": 200, "headers": {"Sec-WebSocket-Protocol": "graphql-transport-ws"}}"#
                .to_vec(),
        ),
        &mut WellBehaved,
    );
    assert_eq!(
        accepted,
        Handled::Upgrade {
            headers: vec![(
                "Sec-WebSocket-Protocol".into(),
                "graphql-transport-ws".into()
            )]
        }
    );
    (s, connection)
}

fn post(s: &mut Box<dyn Instance>, connection: &str, body: &str) -> u16 {
    let mut r = request("POST", &format!("/default/@connections/{connection}"), body);
    r.entry = Some("ws".into());
    r.client = Client::Service;
    answered(s.handle(NOW, 9, "", &r, &mut WellBehaved)).status
}

#[test]
fn a_function_s_result_reaches_the_client_only_through_a_post_or_a_route_response() {
    let (mut s, connection) = connected();
    let (function, event) = invoked(s.message(
        NOW,
        2,
        1,
        Incoming::Text(r#"{"type": "connection_init"}"#.into()),
        &mut WellBehaved,
    ));
    assert_eq!(function, "socket");
    assert_eq!(event["requestContext"]["routeKey"], "$default");
    assert_eq!(event["body"], r#"{"type": "connection_init"}"#);
    let result = br#"{"type": "connection_ack"}"#.to_vec();
    assert_eq!(
        s.resume(NOW, 2, Invoked::Response(result), &mut WellBehaved),
        Handled::Done
    );
    assert!(s.outgoing().is_empty());

    assert_eq!(
        post(&mut s, &connection, r#"{"type":"connection_ack"}"#),
        200
    );
    assert_eq!(
        s.outgoing(),
        [(1, Outgoing::Text(r#"{"type":"connection_ack"}"#.into()))]
    );

    let (function, event) = invoked(s.message(
        NOW,
        3,
        1,
        Incoming::Text(r#"{"action": "echo"}"#.into()),
        &mut WellBehaved,
    ));
    assert_eq!(function, "echo");
    assert_eq!(event["requestContext"]["routeKey"], "echo");
    s.resume(
        NOW,
        3,
        Invoked::Response(br#"{"statusCode": 200, "body": "hi"}"#.to_vec()),
        &mut WellBehaved,
    );
    assert_eq!(s.outgoing(), [(1, Outgoing::Text("hi".into()))]);
}

#[test]
fn a_refused_connect_refuses_the_upgrade() {
    let mut s = websocket_gateway();
    invoked(s.handle(NOW, 1, "", &upgrade(), &mut WellBehaved));
    let a = answered(s.resume(
        NOW,
        1,
        Invoked::Response(br#"{"statusCode": 401}"#.to_vec()),
        &mut WellBehaved,
    ));
    assert_eq!(a.status, 401);
}

/// A chooser that leaves out `$disconnect`.
struct LeaveOut;

impl Chooser for LeaveOut {
    fn choose(&mut self, point: &'static str, _max: u64) -> u64 {
        u64::from(point == pbt_imitation::DISCONNECT)
    }
}

#[test]
fn a_client_that_goes_away_may_cause_no_disconnect_and_its_posts_are_gone() {
    let (mut s, connection) = connected();
    let (_, event) = invoked(s.ended(
        NOW,
        4,
        1,
        Ending::Client { code: Some(1000) },
        &mut WellBehaved,
    ));
    assert_eq!(event["requestContext"]["eventType"], "DISCONNECT");
    assert_eq!(event["requestContext"]["disconnectStatusCode"], 1000);
    assert_eq!(post(&mut s, &connection, "{}"), 410);

    let (mut s, connection) = connected();
    assert_eq!(
        s.ended(NOW, 4, 1, Ending::Client { code: None }, &mut LeaveOut),
        Handled::Done
    );
    assert_eq!(post(&mut s, &connection, "{}"), 410);
}

#[test]
fn a_deleted_connection_is_closed_and_an_idle_one_too() {
    let (mut s, connection) = connected();
    let mut r = request("DELETE", &format!("/@connections/{connection}"), "");
    r.entry = Some("ws".into());
    assert_eq!(
        answered(s.handle(NOW, 9, "", &r, &mut WellBehaved)).status,
        204
    );
    assert_eq!(
        s.outgoing(),
        [(
            1,
            Outgoing::Close {
                code: 1000,
                reason: String::new()
            }
        )]
    );
    assert_eq!(post(&mut s, &connection, "{}"), 410);

    let (mut s, _) = connected();
    assert_eq!(s.next_deadline(), Some(NOW + 10 * 60 * 1000));
    s.advance(NOW + 10 * 60 * 1000, &mut WellBehaved);
    assert_eq!(
        s.outgoing(),
        [(
            1,
            Outgoing::Close {
                code: 1001,
                reason: "Going away".into()
            }
        )]
    );
}

/// A REST API whose proxy route is behind a Cognito authorizer of `cognito.users`.
fn authorized() -> Box<dyn Instance> {
    ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("rest_api", "graphql", vec![]),
                resource(
                    "authorizer",
                    "users",
                    vec![
                        ("api", t("graphql")),
                        ("type", t("cognito_user_pools")),
                        ("user_pool", t("cognito.users")),
                        ("header", t("Authorization")),
                    ],
                ),
                resource(
                    "route",
                    "proxy",
                    vec![
                        ("api", t("graphql")),
                        ("key", t("ANY /{proxy+}")),
                        ("function", t("api")),
                        ("authorizer", t("users")),
                    ],
                ),
                resource(
                    "gateway_response",
                    "cors",
                    vec![
                        ("api", t("graphql")),
                        ("type", t("DEFAULT_4XX")),
                        ("headers", object(&[("Access-Control-Allow-Origin", "*")])),
                    ],
                ),
            ],
        )
        .unwrap()
}

#[test]
fn an_authorizer_passes_the_pool_s_claims_on_as_text() {
    let mut s = authorized();
    let mut r = request("POST", "/graphql", "{}");
    r.headers.push(("Authorization".into(), "a-token".into()));
    let Handled::Call {
        dependency,
        resource,
        operation,
        fields,
    } = s.handle(NOW, 1, "", &r, &mut WellBehaved)
    else {
        panic!("no call")
    };
    assert_eq!(
        (dependency.as_str(), resource.as_str(), operation.as_str()),
        ("cognito", "users", "check")
    );
    assert_eq!(fields[0], ("token".into(), t("a-token")));
    let claims = Val::Object(
        [
            ("email_verified".to_string(), Val::Bool(true)),
            ("exp".to_string(), Val::Int(1_893_456_000)),
            ("cognito:username".to_string(), t("ada")),
            (
                "cognito:groups".to_string(),
                Val::List(vec![t("a"), t("b")]),
            ),
        ]
        .into_iter()
        .collect(),
    );
    let (function, event) = invoked(s.called(
        NOW,
        1,
        Ok(vec![
            ("accepted".into(), Val::Bool(true)),
            ("claims".into(), claims),
        ]),
        &mut WellBehaved,
    ));
    assert_eq!(function, "api");
    let claims = &event["requestContext"]["authorizer"]["claims"];
    assert_eq!(claims["email_verified"], "true");
    assert_eq!(claims["exp"], "Tue Jan 01 00:00:00 UTC 2030");
    assert_eq!(claims["cognito:username"], "ada");
    assert_eq!(claims["cognito:groups"], "a,b");
}

#[test]
fn an_authorizer_refuses_a_missing_or_rejected_token_with_the_4xx_headers() {
    let mut s = authorized();
    let a = answered(s.handle(
        NOW,
        1,
        "",
        &request("POST", "/graphql", "{}"),
        &mut WellBehaved,
    ));
    assert_eq!(a.status, 401);
    assert_eq!(body_of(&a), json!({"message": "Unauthorized"}));
    assert_eq!(header(&a, "Access-Control-Allow-Origin"), Some("*"));

    let mut r = request("POST", "/graphql", "{}");
    r.headers.push(("Authorization".into(), "forged".into()));
    assert!(matches!(
        s.handle(NOW, 2, "", &r, &mut WellBehaved),
        Handled::Call { .. }
    ));
    let refused = vec![
        ("accepted".into(), Val::Bool(false)),
        ("claims".into(), Val::Object(Default::default())),
    ];
    let a = answered(s.called(NOW, 2, Ok(refused), &mut WellBehaved));
    assert_eq!(a.status, 401);
}

/// An HTTP API with `GET /users/{id}` behind a JWT authorizer, and `$default` without one.
fn http_gateway() -> Box<dyn Instance> {
    let route = |name, key: &str, extra: Vec<(&'static str, Val)>| {
        let mut settings = vec![("api", t("http")), ("key", t(key)), ("function", t("api"))];
        settings.extend(extra);
        resource("route", name, settings)
    };
    ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("http_api", "http", vec![("stage", t("$default"))]),
                resource(
                    "authorizer",
                    "users",
                    vec![
                        ("api", t("http")),
                        ("type", t("jwt")),
                        ("user_pool", t("cognito.users")),
                        ("header", t("Authorization")),
                    ],
                ),
                route("user", "GET /users/{id}", vec![("authorizer", t("users"))]),
                route("rest", "$default", vec![]),
            ],
        )
        .unwrap()
}

fn http_request(method: &str, path: &str) -> Request {
    let mut r = request(method, path, "");
    r.entry = Some("http".into());
    r
}

#[test]
fn an_http_api_passes_payload_2_0_with_its_route_and_jwt_claims() {
    let mut s = http_gateway();
    let mut r = http_request("GET", "/users/7");
    r.headers
        .push(("Authorization".into(), "Bearer a-token".into()));
    let Handled::Call { fields, .. } = s.handle(NOW, 1, "", &r, &mut WellBehaved) else {
        panic!("no call")
    };
    assert_eq!(fields[0], ("token".into(), t("a-token")));
    assert_eq!(fields[1], ("token_use".into(), t("any")));
    let claims = Val::Object(
        [
            ("token_use".to_string(), t("access")),
            ("scope".to_string(), t("openid profile")),
            ("exp".to_string(), Val::Int(1_893_456_000)),
            (
                "cognito:groups".to_string(),
                Val::List(vec![t("a"), t("b")]),
            ),
        ]
        .into_iter()
        .collect(),
    );
    let (_, event) = invoked(s.called(
        NOW,
        1,
        Ok(vec![
            ("accepted".into(), Val::Bool(true)),
            ("claims".into(), claims),
        ]),
        &mut WellBehaved,
    ));
    assert_eq!(event["version"], "2.0");
    assert_eq!(event["routeKey"], "GET /users/{id}");
    assert_eq!(event["pathParameters"]["id"], "7");
    let jwt = &event["requestContext"]["authorizer"]["jwt"];
    assert_eq!(jwt["claims"]["exp"], "1893456000");
    assert_eq!(jwt["claims"]["cognito:groups"], "[a b]");
    assert_eq!(jwt["scopes"], json!(["openid", "profile"]));

    // `$default` takes what no other route does; a response without a status is the function URL's 200.
    let (_, event) = invoked(s.handle(NOW, 2, "", &http_request("POST", "/x"), &mut WellBehaved));
    assert_eq!(event["routeKey"], "$default");
    let a = answered(s.resume(
        NOW,
        2,
        Invoked::Response(br#"{"ok": true}"#.to_vec()),
        &mut WellBehaved,
    ));
    assert_eq!((a.status, body_of(&a)), (200, json!({"ok": true})));
}

#[test]
fn an_http_api_answers_its_own_failures() {
    let mut s = http_gateway();
    let a = answered(s.handle(
        NOW,
        1,
        "",
        &http_request("GET", "/users/7"),
        &mut WellBehaved,
    ));
    assert_eq!(
        (a.status, body_of(&a)),
        (401, json!({"message": "Unauthorized"}))
    );
    invoked(s.handle(NOW, 2, "", &http_request("GET", "/"), &mut WellBehaved));
    let a = answered(s.resume(NOW, 2, Invoked::Error(b"{}".to_vec()), &mut WellBehaved));
    assert_eq!(
        (a.status, body_of(&a)),
        (500, json!({"message": "Internal Server Error"}))
    );
    invoked(s.handle(NOW, 3, "", &http_request("GET", "/"), &mut WellBehaved));
    let a = answered(s.resume(NOW, 3, Invoked::Late, &mut WellBehaved));
    assert_eq!(a.status, 503);

    let mut s = ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("http_api", "http", vec![]),
                resource(
                    "route",
                    "health",
                    vec![
                        ("api", t("http")),
                        ("key", t("GET /health")),
                        ("function", t("api")),
                    ],
                ),
            ],
        )
        .unwrap();
    let a = answered(s.handle(NOW, 1, "", &http_request("GET", "/other"), &mut WellBehaved));
    assert_eq!(
        (a.status, body_of(&a)),
        (404, json!({"message": "Not Found"}))
    );
}

#[test]
fn an_authorizer_s_type_is_its_api_s() {
    let e = ApiGateway::new()
        .create(
            &At {
                host: "execute-api.test".into(),
                port: 80,
                secure: false,
            },
            &[],
            &[
                resource("http_api", "http", vec![]),
                resource(
                    "authorizer",
                    "users",
                    vec![
                        ("api", t("http")),
                        ("type", t("cognito_user_pools")),
                        ("user_pool", t("cognito.users")),
                    ],
                ),
            ],
        )
        .unwrap_err();
    assert!(e.contains("\"jwt\" on an HTTP API"), "{e}");
}
