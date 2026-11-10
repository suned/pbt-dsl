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
//! Authorizers and HTTP APIs come later, in ADR 0048's order of work.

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
                        "route",
                        vec![
                            required("api", Type::Resource(&["rest_api", "websocket_api"])),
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
        let mut routes: Vec<Route> = Vec::new();
        for r in resources.iter().filter(|r| r.kind == "route") {
            let what = format!("the route `{}`", r.name);
            let api = text(&r.settings, "api").expect("a required setting");
            let key = text(&r.settings, "key").expect("a required setting");
            let websocket = matches!(apis[&api].kind, ApiKind::WebSocket { .. });
            let parsed = if websocket {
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
                (None, Some(_)) if websocket => {
                    return Err(format!(
                        "{what} is on a WebSocket API, whose routes invoke a `function`; the imitation has no mock routes there"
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
            if !(50..=MAXIMUM_TIMEOUT).contains(&timeout) {
                return Err(format!(
                    "{what}'s `timeout` is between 50ms and 29s, API Gateway's limits"
                ));
            }
            let respond = get(&r.settings, "respond") == Some(&Val::Bool(true));
            if respond && !websocket {
                return Err(format!(
                    "{what}'s `respond` is a WebSocket API's: a REST API's route always answers its client"
                ));
            }
            if respond && matches!(key.as_str(), "$connect" | "$disconnect") {
                return Err(format!(
                    "{what}'s `respond` sends the function's result to the client, which `{key}` has no WebSocket for"
                ));
            }
            routes.push(Route {
                name: r.name.clone(),
                api,
                key: parsed,
                target,
                timeout,
                respond,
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
    /// The path of the field of a message's JSON body whose value is the key of the route it takes.
    WebSocket {
        selection: Vec<String>,
    },
}

/// A route's key: a method and a path on a REST API, the key itself on a WebSocket API.
#[derive(Debug, Clone, PartialEq, Eq)]
enum RouteKey {
    Rest(Method, Path),
    WebSocket(String),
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
}

/// What waits for the function a route invoked.
#[derive(Debug, Clone)]
enum Pending {
    /// A REST API's request.
    Rest { api: String, request_id: String },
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
        let Some((route, params)) = routes::choose(
            self.routes.iter().filter(|r| r.api == api),
            |r| match &r.key {
                RouteKey::Rest(method, path) => (method, path),
                RouteKey::WebSocket(_) => unreachable!("a REST API's route"),
            },
            &request.method,
            path,
        ) else {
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
                    path_parameters: &params,
                    stage: &stage,
                    request_id: &request_id,
                    api_id: api,
                    account: &self.account,
                    domain,
                    now_ms: now,
                    claims: None,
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
                    ApiKind::Rest => self.rest(now, id, &api, request),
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

/// What the tests read of an answer.
#[cfg(test)]
fn body_of(answer: &Answer) -> serde_json::Value {
    serde_json::from_slice(&answer.body).unwrap()
}

#[cfg(test)]
mod tests;
