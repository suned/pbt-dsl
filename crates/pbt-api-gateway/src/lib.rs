//! Amazon API Gateway in front of Lambda functions, imitated (ADR 0048). It is written against
//! `pbt-imitation`, with the payload formats of `pbt-lambda`, which function URLs share.
//!
//! Each API is an entry point: clients, the specification's request lines and the services, connect to it,
//! and the imitation picks the route each request takes, with API Gateway's precedence. A route with a
//! `function` invokes it through its platform, which the framework does while the request is held, and
//! translates in each direction as a Lambda proxy integration does; a route with a `mock_status` answers
//! itself. What the gateway answers on its own, such as `403` for a path no route matches, `502` for a
//! response it cannot read and `504` past a route's timeout, carries the headers of the API's gateway
//! responses.
//!
//! A WebSocket API holds each client's WebSocket as a session: it invokes its `$connect` route before it
//! accepts the upgrade, the route its route selection expression picks for each message, and its
//! `$disconnect` route when the connection ends, unless the `disconnect` choice leaves that out. What a
//! client receives is posted through the Management API, which the API serves at its own address, or, on a
//! route with `respond`, the function's result.
//!
//! A REST API's route may be behind a Cognito authorizer, which asks an imitated user pool to check each
//! token, a call between imitations, and passes the token's claims on to the function as text.
//!
//! An HTTP API invokes its function with payload format 2.0, as a function URL does, with the route's key
//! and parameters and, behind a JWT authorizer, the claims of a token the user pool accepts, and answers on
//! its own with `404`, `500` and `503`.

mod routes;
mod websocket;

use std::collections::BTreeMap;

use pbt_imitation::{
    Answer, At, ChoicePoint, Chooser, Declaration, Ending, Handled, Imitation, Incoming, Instance,
    Invoked, Observed, Outgoing, Performed, Refusal, Request, RequestId, Resource, ResourceKind,
    SessionId, Setting, StateType, Type, Val,
};
use serde_json::json;

use routes::{Method, Path};

pub struct ApiGateway {
    declaration: Declaration,
}

impl Default for ApiGateway {
    fn default() -> Self {
        Self::new()
    }
}

/// A route's longest wait for its function, which is also the default: API Gateway's integration timeout.
const MAXIMUM_TIMEOUT: i64 = 29_000;

/// An HTTP API's longest integration timeout.
const HTTP_MAXIMUM_TIMEOUT: i64 = 30_000;

/// The kinds of answer a gateway response changes, as API Gateway names them.
const RESPONSE_TYPES: [&str; 6] = [
    "DEFAULT_4XX",
    "DEFAULT_5XX",
    "MISSING_AUTHENTICATION_TOKEN",
    "UNAUTHORIZED",
    "INTEGRATION_TIMEOUT",
    "INTEGRATION_FAILURE",
];

impl ApiGateway {
    pub fn new() -> ApiGateway {
        let setting = |name, ty, default: Option<Val>| Setting {
            name,
            ty,
            default,
            required: false,
        };
        let required = |name, ty| Setting {
            name,
            ty,
            default: None,
            required: true,
        };
        let kind = |name, settings, state, entry| ResourceKind {
            name,
            settings,
            state,
            state_type: StateType::Bodies,
            entry,
        };
        ApiGateway {
            declaration: Declaration {
                name: "api_gateway",
                adapter: "http",
                handle: "connection",
                settings: vec![
                    setting("region", Type::Text, Some(Val::Text("eu-west-1".into()))),
                    setting(
                        "account",
                        Type::Text,
                        Some(Val::Text("000000000000".into())),
                    ),
                ],
                resources: vec![
                    kind(
                        "rest_api",
                        vec![setting(
                            "stage",
                            Type::Text,
                            Some(Val::Text("default".into())),
                        )],
                        "nothing",
                        true,
                    ),
                    kind(
                        "websocket_api",
                        vec![
                            setting("stage", Type::Text, Some(Val::Text("default".into()))),
                            setting(
                                "route_selection",
                                Type::Text,
                                Some(Val::Text("$request.body.action".into())),
                            ),
                        ],
                        "nothing",
                        true,
                    ),
                    kind(
                        "http_api",
                        vec![setting(
                            "stage",
                            Type::Text,
                            Some(Val::Text("$default".into())),
                        )],
                        "nothing",
                        true,
                    ),
                    kind(
                        "route",
                        vec![
                            required(
                                "api",
                                Type::Resource(&["rest_api", "websocket_api", "http_api"]),
                            ),
                            required("key", Type::Text),
                            setting("function", Type::Function, None),
                            setting("mock_status", Type::Integer, None),
                            setting("response_headers", Type::Json, None),
                            setting(
                                "timeout",
                                Type::Duration,
                                Some(Val::Duration(MAXIMUM_TIMEOUT)),
                            ),
                            setting("respond", Type::Bool, Some(Val::Bool(false))),
                            setting("authorizer", Type::Resource(&["authorizer"]), None),
                        ],
                        "nothing",
                        false,
                    ),
                    kind(
                        "authorizer",
                        vec![
                            required("api", Type::Resource(&["rest_api", "http_api"])),
                            required("type", Type::Text),
                            required(
                                "user_pool",
                                Type::Reference {
                                    imitation: "cognito",
                                    kind: "user_pool",
                                },
                            ),
                            setting(
                                "header",
                                Type::Text,
                                Some(Val::Text("Authorization".into())),
                            ),
                        ],
                        "nothing",
                        false,
                    ),
                    kind(
                        "gateway_response",
                        vec![
                            required("api", Type::Resource(&["rest_api"])),
                            required("type", Type::Text),
                            setting("headers", Type::Json, None),
                        ],
                        "nothing",
                        false,
                    ),
                ],
                operations: Vec::new(),
                observations: Vec::new(),
                choice_points: vec![ChoicePoint {
                    name: pbt_imitation::DISCONNECT,
                    description: "when a client closes its WebSocket or a function deletes its connection: 0 invokes `$disconnect`, 1 leaves it out, as API Gateway may",
                }],
            },
        }
    }
}

fn text(settings: &[(String, Val)], name: &str) -> Option<String> {
    settings.iter().find_map(|(n, v)| match v {
        Val::Text(t) if n == name => Some(t.clone()),
        _ => None,
    })
}

fn get<'a>(settings: &'a [(String, Val)], name: &str) -> Option<&'a Val> {
    settings
        .iter()
        .find(|(n, v)| n == name && *v != Val::Null)
        .map(|(_, v)| v)
}

/// A JSON object of text, as headers are given.
fn headers_of(v: Option<&Val>, what: &str) -> Result<Vec<(String, String)>, String> {
    match v {
        None => Ok(Vec::new()),
        Some(Val::Object(fields)) => fields
            .iter()
            .map(|(k, v)| match v {
                Val::Text(t) => Ok((k.clone(), t.clone())),
                other => Err(format!(
                    "{what}'s headers are text; \"{k}\" is {}",
                    other.to_json()
                )),
            })
            .collect(),
        Some(other) => Err(format!(
            "{what}'s headers are an object of text, such as {{\"Access-Control-Allow-Origin\": \"*\"}}; this is {}",
            other.to_json()
        )),
    }
}

impl Imitation for ApiGateway {
    fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    fn create(
        &self,
        _at: &At,
        settings: &[(String, Val)],
        resources: &[Resource],
    ) -> Result<Box<dyn Instance>, String> {
        let account = text(settings, "account").unwrap_or_else(|| "000000000000".into());
        let mut apis: BTreeMap<String, Api> = BTreeMap::new();
        for r in resources {
            let stage = text(&r.settings, "stage").unwrap_or_else(|| "default".into());
            let kind = match r.kind.as_str() {
                "rest_api" => ApiKind::Rest,
                "http_api" => ApiKind::Http,
                "websocket_api" => {
                    let expression = text(&r.settings, "route_selection")
                        .unwrap_or_else(|| "$request.body.action".into());
                    let selection = expression
                        .strip_prefix("$request.body.")
                        .filter(|p| !p.is_empty())
                        .map(|p| p.split('.').map(str::to_string).collect())
                        .ok_or_else(|| {
                            format!(
                                "the WebSocket API `{}`'s `route_selection` is a field of a message's JSON body, such as \"$request.body.action\"; \"{expression}\" is not one the imitation reads",
                                r.name
                            )
                        })?;
                    ApiKind::WebSocket { selection }
                }
                _ => continue,
            };
            apis.insert(r.name.clone(), Api { stage, kind });
        }
        let mut authorizers: BTreeMap<String, Authorizer> = BTreeMap::new();
        for r in resources.iter().filter(|r| r.kind == "authorizer") {
            let what = format!("the authorizer `{}`", r.name);
            let kind = text(&r.settings, "type").expect("a required setting");
            let api = text(&r.settings, "api").expect("a required setting");
            let jwt = matches!(apis[&api].kind, ApiKind::Http);
            let (wants, on) = if jwt {
                ("jwt", "an HTTP API")
            } else {
                ("cognito_user_pools", "a REST API")
            };
            if kind != wants {
                return Err(format!(
                    "{what}'s `type` is \"{wants}\" on {on}; \"{kind}\" is not one the imitation has there"
                ));
            }
            let pool = text(&r.settings, "user_pool").expect("a required setting");
            let (dependency, pool) = pool.split_once('.').expect("checked: a reference");
            authorizers.insert(
                r.name.clone(),
                Authorizer {
                    api,
                    jwt,
                    dependency: dependency.to_string(),
                    pool: pool.to_string(),
                    header: text(&r.settings, "header").unwrap_or_else(|| "Authorization".into()),
                },
            );
        }
        let mut routes: Vec<Route> = Vec::new();
        for r in resources.iter().filter(|r| r.kind == "route") {
            let what = format!("the route `{}`", r.name);
            let api = text(&r.settings, "api").expect("a required setting");
            let key = text(&r.settings, "key").expect("a required setting");
            let websocket = matches!(apis[&api].kind, ApiKind::WebSocket { .. });
            let http = matches!(apis[&api].kind, ApiKind::Http);
            let parsed = if http && key == "$default" {
                RouteKey::CatchAll
            } else if websocket {
                if key.is_empty() {
                    return Err(format!(
                        "{what}'s `key` is \"$connect\", \"$disconnect\", \"$default\" or a value of the API's route selection expression"
                    ));
                }
                RouteKey::WebSocket(key.clone())
            } else {
                let (method, path) = routes::parse_key(&key).map_err(|e| format!("{what}: {e}"))?;
                RouteKey::Rest(method, path)
            };
            if let Some(other) = routes.iter().find(|o| o.api == api && o.key == parsed) {
                return Err(format!(
                    "{what} and the route `{}` have the same key, \"{key}\", in `{api}`",
                    other.name
                ));
            }
            let target = match (
                text(&r.settings, "function"),
                get(&r.settings, "mock_status"),
            ) {
                (Some(f), None) => {
                    if get(&r.settings, "response_headers").is_some() {
                        return Err(format!(
                            "{what}'s `response_headers` are a mock's; a function's route answers with what the function returns"
                        ));
                    }
                    Target::Function(f)
                }
                (None, Some(_)) if websocket || http => {
                    return Err(format!(
                        "{what} is on a WebSocket or HTTP API, whose routes invoke a `function`; API Gateway has no mock routes there"
                    ));
                }
                (None, Some(Val::Int(status))) if (100..600).contains(status) => Target::Mock {
                    status: *status as u16,
                    headers: headers_of(get(&r.settings, "response_headers"), &what)?,
                },
                (None, Some(other)) => {
                    return Err(format!(
                        "{what}'s `mock_status` is an HTTP status, such as 204; {} is not",
                        other.to_json()
                    ));
                }
                _ => {
                    return Err(format!(
                        "{what} has either a `function`, which it invokes, or a `mock_status`, which it answers itself"
                    ));
                }
            };
            let timeout = match get(&r.settings, "timeout") {
                Some(Val::Duration(d)) => *d,
                _ => MAXIMUM_TIMEOUT,
            };
            let (most, limit) = if http {
                (HTTP_MAXIMUM_TIMEOUT, "30s")
            } else {
                (MAXIMUM_TIMEOUT, "29s")
            };
            if !(50..=most).contains(&timeout) {
                return Err(format!(
                    "{what}'s `timeout` is between 50ms and {limit}, API Gateway's limits"
                ));
            }
            let respond = get(&r.settings, "respond") == Some(&Val::Bool(true));
            if respond && !websocket {
                return Err(format!(
                    "{what}'s `respond` is a WebSocket API's: a REST or HTTP API's route always answers its client"
                ));
            }
            if respond && matches!(key.as_str(), "$connect" | "$disconnect") {
                return Err(format!(
                    "{what}'s `respond` sends the function's result to the client, which `{key}` has no WebSocket for"
                ));
            }
            let authorizer = text(&r.settings, "authorizer");
            if let Some(a) = &authorizer
                && authorizers[a].api != api
            {
                return Err(format!(
                    "{what} is on `{api}`, and its authorizer `{a}` is on `{}`; a route's authorizer is its own API's",
                    authorizers[a].api
                ));
            }
            routes.push(Route {
                name: r.name.clone(),
                api,
                key: parsed,
                target,
                timeout,
                respond,
                authorizer,
            });
        }
        let mut responses: BTreeMap<(String, String), Vec<(String, String)>> = BTreeMap::new();
        for r in resources.iter().filter(|r| r.kind == "gateway_response") {
            let what = format!("the gateway response `{}`", r.name);
            let api = text(&r.settings, "api").expect("a required setting");
            let kind = text(&r.settings, "type").expect("a required setting");
            if !RESPONSE_TYPES.contains(&kind.as_str()) {
                return Err(format!(
                    "{what}'s `type` is one of {}; \"{kind}\" is not one the imitation answers",
                    RESPONSE_TYPES
                        .iter()
                        .map(|t| format!("\"{t}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            let headers = headers_of(get(&r.settings, "headers"), &what)?;
            if responses
                .insert((api.clone(), kind.clone()), headers)
                .is_some()
            {
                return Err(format!(
                    "`{api}` has two gateway responses of type \"{kind}\""
                ));
            }
        }
        Ok(Box::new(State {
            account,
            apis,
            authorizers,
            routes,
            responses,
            requests: 0,
            pending: BTreeMap::new(),
            connections: BTreeMap::new(),
            sessions: BTreeMap::new(),
            connections_made: 0,
            outgoing: Vec::new(),
        }))
    }
}

#[derive(Debug, Clone)]
struct Api {
    stage: String,
    kind: ApiKind,
}

#[derive(Debug, Clone)]
enum ApiKind {
    Rest,
    Http,
    /// The path of the field of a message's JSON body whose value is the key of the route it takes.
    WebSocket {
        selection: Vec<String>,
    },
}

/// A route's key: a method and a path on a REST or HTTP API, the key itself on a WebSocket API, and an
/// HTTP API's `$default`, which takes what no other route does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RouteKey {
    Rest(Method, Path),
    WebSocket(String),
    CatchAll,
}

#[derive(Debug, Clone)]
enum Target {
    Function(String),
    Mock {
        status: u16,
        headers: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone)]
struct Route {
    name: String,
    api: String,
    key: RouteKey,
    target: Target,
    /// How long the gateway waits for the function, in milliseconds.
    timeout: i64,
    /// On a WebSocket API, whether the function's result is sent to the client.
    respond: bool,
    /// The authorizer a request must pass first, on a REST API.
    authorizer: Option<String>,
}

/// A Cognito authorizer, or a JWT authorizer on an HTTP API: the user pool whose tokens it accepts, and the
/// header it takes them from.
#[derive(Debug, Clone)]
struct Authorizer {
    api: String,
    jwt: bool,
    dependency: String,
    pool: String,
    header: String,
}

/// What waits for the function a route invoked.
#[derive(Debug, Clone)]
enum Pending {
    /// A REST API's request.
    Rest { api: String, request_id: String },
    /// An HTTP API's request.
    Http { request_id: String },
    /// A REST API's request, for its authorizer's user pool to check the token.
    Authorize {
        api: String,
        request_id: String,
        route: Box<Route>,
        params: routes::Parameters,
        request: Box<Request>,
    },
    /// A WebSocket's upgrade, for `$connect`.
    Connect { connection: String },
    /// A message, for its route.
    Message {
        connection: String,
        respond: bool,
        request_id: String,
    },
    /// A connection's end, for `$disconnect`.
    Disconnect,
}

#[derive(Debug, Clone)]
struct State {
    account: String,
    apis: BTreeMap<String, Api>,
    authorizers: BTreeMap<String, Authorizer>,
    routes: Vec<Route>,
    /// The headers of each gateway response, by API and type.
    responses: BTreeMap<(String, String), Vec<(String, String)>>,
    /// How many requests the gateway has taken, which makes each one's id.
    requests: u64,
    pending: BTreeMap<RequestId, Pending>,
    /// The WebSocket APIs' connections, by id, while they are open or closing.
    connections: BTreeMap<String, websocket::Connection>,
    /// The connection of each session the framework holds.
    sessions: BTreeMap<SessionId, String>,
    /// How many connections the gateway has made, which makes each one's id.
    connections_made: u64,
    /// What the gateway sends on its sessions, until the framework takes it.
    outgoing: Vec<(SessionId, Outgoing)>,
}

impl State {
    fn request_id(&mut self) -> String {
        self.requests += 1;
        format!("00000000-0000-4000-a000-{:012x}", self.requests)
    }

    /// An answer of the gateway's own, of `kind`, with the headers of the API's gateway response of that
    /// type, or else of its default for the status's class.
    fn gateway_answer(
        &self,
        api: &str,
        kind: &str,
        status: u16,
        message: &str,
        request_id: &str,
    ) -> Answer {
        let class = if status < 500 {
            "DEFAULT_4XX"
        } else {
            "DEFAULT_5XX"
        };
        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("x-amzn-RequestId".to_string(), request_id.to_string()),
        ];
        let error_type = match kind {
            "MISSING_AUTHENTICATION_TOKEN" => Some("MissingAuthenticationTokenException"),
            "UNAUTHORIZED" => Some("UnauthorizedException"),
            _ if status >= 500 => Some("InternalServerErrorException"),
            _ => None,
        };
        if let Some(t) = error_type {
            headers.push(("x-amzn-ErrorType".to_string(), t.to_string()));
        }
        let own = self
            .responses
            .get(&(api.to_string(), kind.to_string()))
            .or_else(|| self.responses.get(&(api.to_string(), class.to_string())));
        headers.extend(own.cloned().unwrap_or_default());
        Answer {
            status,
            headers,
            body: json!({"message": message}).to_string().into_bytes(),
        }
    }

    fn rest(&mut self, now: i64, id: RequestId, api: &str, request: &Request) -> Handled {
        let request_id = self.request_id();
        let path = request.path.split('?').next().unwrap_or_default();
        let http = matches!(self.apis[api].kind, ApiKind::Http);
        let chosen = routes::choose(
            self.routes
                .iter()
                .filter(|r| r.api == api && matches!(r.key, RouteKey::Rest(..))),
            |r| match &r.key {
                RouteKey::Rest(method, path) => (method, path),
                _ => unreachable!("a route with a method and a path"),
            },
            &request.method,
            path,
        )
        .or_else(|| {
            self.routes
                .iter()
                .find(|r| r.api == api && r.key == RouteKey::CatchAll)
                .map(|r| (r, Vec::new()))
        });
        let Some((route, params)) = chosen else {
            if http {
                return http_answer(404, "Not Found", &request_id);
            }
            return Handled::Answer {
                answer: self.gateway_answer(
                    api,
                    "MISSING_AUTHENTICATION_TOKEN",
                    403,
                    "Missing Authentication Token",
                    &request_id,
                ),
                poll: false,
            };
        };
        let route = route.clone();
        if let Some(name) = &route.authorizer {
            let a = &self.authorizers[name];
            // A JWT authorizer takes the token with or without `Bearer `.
            let token = request.header(&a.header).map(|t| match a.jwt {
                true => t
                    .strip_prefix("Bearer ")
                    .or_else(|| t.strip_prefix("bearer "))
                    .unwrap_or(t),
                false => t,
            });
            let Some(token) = token.filter(|t| !t.is_empty()) else {
                return self.unauthorized(api, &request_id);
            };
            let token_use = if a.jwt { "any" } else { "id" };
            let call = Handled::Call {
                dependency: a.dependency.clone(),
                resource: a.pool.clone(),
                operation: "check".into(),
                fields: vec![
                    ("token".into(), Val::Text(token.to_string())),
                    ("token_use".into(), Val::Text(token_use.into())),
                ],
            };
            self.pending.insert(
                id,
                Pending::Authorize {
                    api: api.to_string(),
                    request_id,
                    route: Box::new(route),
                    params,
                    request: Box::new(request.clone()),
                },
            );
            return call;
        }
        self.dispatch(now, id, api, &route, &params, request, request_id, None)
    }

    /// The authorizer's refusal: `401` `{"message": "Unauthorized"}`, and the function is not invoked.
    fn unauthorized(&self, api: &str, request_id: &str) -> Handled {
        if matches!(self.apis[api].kind, ApiKind::Http) {
            return http_answer(401, "Unauthorized", request_id);
        }
        Handled::Answer {
            answer: self.gateway_answer(api, "UNAUTHORIZED", 401, "Unauthorized", request_id),
            poll: false,
        }
    }

    /// What a REST or HTTP API's route does with a request that may reach it: a mock's answer, or its
    /// function invoked, with the authorizer's claims, each as text.
    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &mut self,
        now: i64,
        id: RequestId,
        api: &str,
        route: &Route,
        params: &routes::Parameters,
        request: &Request,
        request_id: String,
        claims: Option<Claims>,
    ) -> Handled {
        if matches!(self.apis[api].kind, ApiKind::Http) {
            return self.http(now, id, api, route, params, request, request_id, claims);
        }
        let claims = claims.map(|c| c.text);
        match &route.target {
            Target::Mock { status, headers } => {
                let mut headers = headers.clone();
                headers.push(("x-amzn-RequestId".to_string(), request_id));
                Handled::Answer {
                    answer: Answer {
                        status: *status,
                        headers,
                        body: Vec::new(),
                    },
                    poll: false,
                }
            }
            Target::Function(function) => {
                let host = request.header("Host").unwrap_or_default();
                let domain = host.rsplit_once(':').map_or(host, |(h, _)| h);
                let stage = self.apis[api].stage.clone();
                let RouteKey::Rest(_, resource) = &route.key else {
                    unreachable!("a REST API's route")
                };
                let event = pbt_lambda::rest::event(&pbt_lambda::rest::RestRequest {
                    method: &request.method,
                    path: &request.path,
                    headers: &request.headers,
                    body: &request.body,
                    resource: &resource.to_string(),
                    path_parameters: params,
                    stage: &stage,
                    request_id: &request_id,
                    api_id: api,
                    account: &self.account,
                    domain,
                    now_ms: now,
                    claims: claims.as_ref(),
                });
                self.pending.insert(
                    id,
                    Pending::Rest {
                        api: api.to_string(),
                        request_id,
                    },
                );
                Handled::Invoke {
                    function: function.clone(),
                    payload: event.to_string().into_bytes(),
                    wait: route.timeout,
                }
            }
        }
    }
}

impl State {
    /// An HTTP API's route invokes its function with payload format 2.0.
    #[allow(clippy::too_many_arguments)]
    fn http(
        &mut self,
        now: i64,
        id: RequestId,
        api: &str,
        route: &Route,
        params: &routes::Parameters,
        request: &Request,
        request_id: String,
        claims: Option<Claims>,
    ) -> Handled {
        let Target::Function(function) = &route.target else {
            unreachable!("an HTTP API's route invokes a function")
        };
        let host = request.header("Host").unwrap_or_default();
        let domain = host.rsplit_once(':').map_or(host, |(h, _)| h);
        let route_key = match &route.key {
            RouteKey::Rest(Method::Any, path) => format!("ANY {path}"),
            RouteKey::Rest(Method::Named(m), path) => format!("{m} {path}"),
            _ => "$default".to_string(),
        };
        let stage = self.apis[api].stage.clone();
        let jwt = claims.as_ref().map(|c| (&c.jwt, c.scopes.clone()));
        let event = pbt_lambda::http_api::event(&pbt_lambda::http_api::HttpRequest {
            method: &request.method,
            path: &request.path,
            headers: &request.headers,
            body: &request.body,
            route_key: &route_key,
            path_parameters: params,
            stage: &stage,
            request_id: &request_id,
            api_id: api,
            account: &self.account,
            domain,
            now_ms: now,
            jwt,
        });
        self.pending.insert(id, Pending::Http { request_id });
        Handled::Invoke {
            function: function.clone(),
            payload: event.to_string().into_bytes(),
            wait: route.timeout,
        }
    }
}

/// An authorizer's claims of a token, as each kind of API passes them on.
#[derive(Debug, Clone)]
struct Claims {
    /// As a REST API's Cognito authorizer writes them.
    text: serde_json::Map<String, serde_json::Value>,
    /// As an HTTP API's JWT authorizer writes them, with the access token's scopes.
    jwt: serde_json::Map<String, serde_json::Value>,
    scopes: Option<Vec<String>>,
}

impl Claims {
    fn of(claims: &BTreeMap<String, Val>) -> Claims {
        let scopes = match (claims.get("token_use"), claims.get("scope")) {
            (Some(Val::Text(u)), Some(Val::Text(s))) if u == "access" => {
                Some(s.split_whitespace().map(str::to_string).collect())
            }
            _ => None,
        };
        Claims {
            text: claims
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::from(claim_text(k, v))))
                .collect(),
            jwt: claims
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::from(jwt_claim_text(v))))
                .collect(),
            scopes,
        }
    }
}

/// An HTTP API's own answer: a JSON message, with its request id.
fn http_answer(status: u16, message: &str, request_id: &str) -> Handled {
    Handled::Answer {
        answer: Answer {
            status,
            headers: vec![
                ("Content-Type".to_string(), "application/json".to_string()),
                ("apigw-requestid".to_string(), request_id.to_string()),
            ],
            body: json!({"message": message}).to_string().into_bytes(),
        },
        poll: false,
    }
}

impl Instance for State {
    fn clone_box(&self) -> Box<dyn Instance> {
        Box::new(self.clone())
    }

    fn handle(
        &mut self,
        now: i64,
        id: RequestId,
        _host: &str,
        request: &Request,
        _c: &mut dyn Chooser,
    ) -> Handled {
        match &request.entry {
            Some(api) if self.apis.contains_key(api) => {
                let api = api.clone();
                match self.apis[&api].kind {
                    ApiKind::Rest | ApiKind::Http => self.rest(now, id, &api, request),
                    ApiKind::WebSocket { .. } => self.websocket(now, id, &api, request),
                }
            }
            Some(other) => {
                Handled::Unsupported(format!("a request to `{other}`, which is not an API"))
            }
            None => Handled::Unsupported(format!(
                "{} {} at the gateway's own address: API Gateway's control plane is not imitated; a client reaches an API at its own address",
                request.method, request.path
            )),
        }
    }

    fn resume(
        &mut self,
        now: i64,
        id: RequestId,
        invoked: Invoked,
        _c: &mut dyn Chooser,
    ) -> Handled {
        let Some(p) = self.pending.remove(&id) else {
            return Handled::Unsupported(format!(
                "an invocation for request {id}, which nothing asked for"
            ));
        };
        let (api, request_id) = match p {
            Pending::Rest { api, request_id } => (api, request_id),
            Pending::Connect { connection } => return self.connected(now, id, connection, invoked),
            Pending::Message {
                connection,
                respond,
                request_id,
            } => return self.answered(&connection, respond, &request_id, invoked),
            Pending::Disconnect => return Handled::Done,
            Pending::Http { request_id } => {
                return match invoked {
                    Invoked::Response(raw) => match pbt_lambda::http_api::response(&raw) {
                        Some((status, mut headers, body)) => {
                            headers.push(("apigw-requestid".into(), request_id));
                            Handled::Answer {
                                answer: Answer {
                                    status,
                                    headers,
                                    body,
                                },
                                poll: false,
                            }
                        }
                        None => http_answer(500, "Internal Server Error", &request_id),
                    },
                    Invoked::Error(_) => http_answer(500, "Internal Server Error", &request_id),
                    Invoked::Late => http_answer(503, "Service Unavailable", &request_id),
                };
            }
            Pending::Authorize { .. } => {
                return Handled::Unsupported(format!(
                    "an invocation for request {id}, which waits for its authorizer"
                ));
            }
        };
        let failed = |s: &State| {
            s.gateway_answer(
                &api,
                "DEFAULT_5XX",
                502,
                "Internal server error",
                &request_id,
            )
        };
        let answer = match invoked {
            Invoked::Response(raw) => match pbt_lambda::rest::response(&raw) {
                Some((status, mut headers, body)) => {
                    if !headers
                        .iter()
                        .any(|(n, _)| n.eq_ignore_ascii_case("content-type"))
                    {
                        headers.push(("Content-Type".into(), "application/json".into()));
                    }
                    headers.push(("x-amzn-RequestId".into(), request_id.clone()));
                    Answer {
                        status,
                        headers,
                        body,
                    }
                }
                None => failed(self),
            },
            Invoked::Error(_) => failed(self),
            Invoked::Late => self.gateway_answer(
                &api,
                "INTEGRATION_TIMEOUT",
                504,
                "Endpoint request timed out",
                &request_id,
            ),
        };
        Handled::Answer {
            answer,
            poll: false,
        }
    }

    fn called(
        &mut self,
        now: i64,
        id: RequestId,
        result: Result<Vec<(String, Val)>, String>,
        _c: &mut dyn Chooser,
    ) -> Handled {
        let Some(Pending::Authorize {
            api,
            request_id,
            route,
            params,
            request,
        }) = self.pending.remove(&id)
        else {
            return Handled::Unsupported(format!(
                "a call for request {id}, which nothing asked for"
            ));
        };
        let fields = match result {
            Ok(fields) => fields,
            Err(why) => {
                return Handled::Unsupported(format!(
                    "the authorizer's user pool refused to check a token: {why}"
                ));
            }
        };
        let field = |n: &str| fields.iter().find(|(k, _)| k == n).map(|(_, v)| v);
        match (field("accepted"), field("claims")) {
            (Some(Val::Bool(true)), Some(Val::Object(claims))) => {
                let claims = Claims::of(claims);
                self.dispatch(
                    now,
                    id,
                    &api,
                    &route,
                    &params,
                    &request,
                    request_id,
                    Some(claims),
                )
            }
            _ => self.unauthorized(&api, &request_id),
        }
    }

    fn message(
        &mut self,
        now: i64,
        id: RequestId,
        session: SessionId,
        message: Incoming,
        _c: &mut dyn Chooser,
    ) -> Handled {
        self.on_message(now, id, session, message)
    }

    fn ended(
        &mut self,
        now: i64,
        id: RequestId,
        session: SessionId,
        ending: Ending,
        c: &mut dyn Chooser,
    ) -> Handled {
        self.on_end(now, id, session, ending, c)
    }

    fn outgoing(&mut self) -> Vec<(SessionId, Outgoing)> {
        std::mem::take(&mut self.outgoing)
    }

    fn abandon(&mut self, id: RequestId) {
        self.abandoned(id);
        self.pending.remove(&id);
    }

    fn ready(&self, _operation: &str, _resource: &str) -> bool {
        false
    }

    fn perform(
        &mut self,
        _now: i64,
        operation: &str,
        _resource: &str,
        _args: &[(String, Val)],
        _c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        Err(Refusal::Mistake(format!(
            "API Gateway has no operation `{operation}`; a request line reaches an API, as `to gateway.<api>`"
        )))
    }

    fn results(&self, _operation: &str, _delivered: &Val) -> Vec<(String, Val)> {
        Vec::new()
    }

    fn advance(&mut self, now: i64, _c: &mut dyn Chooser) -> Vec<(RequestId, Answer)> {
        self.expire(now);
        Vec::new()
    }

    fn next_deadline(&self) -> Option<i64> {
        self.connections
            .values()
            .filter_map(websocket::Connection::deadline)
            .min()
    }

    fn idle(&self) -> bool {
        true
    }

    fn read(&self, _resource: &str) -> Val {
        Val::List(Vec::new())
    }

    fn observations(&mut self) -> Vec<Observed> {
        Vec::new()
    }
}

/// A claim as a REST API's Cognito authorizer passes it on: as text, `true` as `"true"`, a list joined
/// with commas, and `exp` and `iat` as Java writes a date, as API Gateway does.
fn claim_text(name: &str, v: &Val) -> String {
    match (name, v) {
        ("exp" | "iat", Val::Int(secs)) => java_date(*secs),
        (_, Val::Text(t)) => t.clone(),
        (_, Val::List(items)) => items
            .iter()
            .map(|i| claim_text("", i))
            .collect::<Vec<_>>()
            .join(","),
        (_, other) => other.to_json().to_string(),
    }
}

/// A claim as an HTTP API's JWT authorizer passes it on: as text, a number as it is written, and a list
/// in brackets, its items apart by spaces.
fn jwt_claim_text(v: &Val) -> String {
    match v {
        Val::Text(t) => t.clone(),
        Val::List(items) => format!(
            "[{}]",
            items
                .iter()
                .map(jwt_claim_text)
                .collect::<Vec<_>>()
                .join(" ")
        ),
        other => other.to_json().to_string(),
    }
}

/// `secs` since the Unix epoch as Java's `Date.toString` writes it in UTC: `Tue Jan 01 00:00:00 UTC 2030`.
fn java_date(secs: i64) -> String {
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{} {} {day:02} {:02}:{:02}:{:02} UTC {year}",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// What the tests read of an answer.
#[cfg(test)]
fn body_of(answer: &Answer) -> serde_json::Value {
    serde_json::from_slice(&answer.body).unwrap()
}

#[cfg(test)]
mod tests;
