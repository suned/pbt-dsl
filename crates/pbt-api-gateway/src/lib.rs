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
//! REST APIs come first, in ADR 0048's order of work; authorizers, WebSocket APIs and HTTP APIs come after.

mod routes;

use std::collections::BTreeMap;

use pbt_imitation::{
    Answer, At, Chooser, Declaration, Handled, Imitation, Instance, Invoked, Observed, Performed,
    Refusal, Request, RequestId, Resource, ResourceKind, Setting, StateType, Type, Val,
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
                        "route",
                        vec![
                            required("api", Type::Resource("rest_api")),
                            required("key", Type::Text),
                            setting("function", Type::Function, None),
                            setting("mock_status", Type::Integer, None),
                            setting("response_headers", Type::Json, None),
                            setting(
                                "timeout",
                                Type::Duration,
                                Some(Val::Duration(MAXIMUM_TIMEOUT)),
                            ),
                        ],
                        "nothing",
                        false,
                    ),
                    kind(
                        "gateway_response",
                        vec![
                            required("api", Type::Resource("rest_api")),
                            required("type", Type::Text),
                            setting("headers", Type::Json, None),
                        ],
                        "nothing",
                        false,
                    ),
                ],
                operations: Vec::new(),
                observations: Vec::new(),
                choice_points: Vec::new(),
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
        let apis: BTreeMap<String, Api> = resources
            .iter()
            .filter(|r| r.kind == "rest_api")
            .map(|r| {
                (
                    r.name.clone(),
                    Api {
                        stage: text(&r.settings, "stage").unwrap_or_else(|| "default".into()),
                    },
                )
            })
            .collect();
        let mut routes: Vec<Route> = Vec::new();
        for r in resources.iter().filter(|r| r.kind == "route") {
            let what = format!("the route `{}`", r.name);
            let api = text(&r.settings, "api").expect("a required setting");
            let key = text(&r.settings, "key").expect("a required setting");
            let (method, path) = routes::parse_key(&key).map_err(|e| format!("{what}: {e}"))?;
            if let Some(other) = routes
                .iter()
                .find(|o| o.api == api && o.method == method && o.path == path)
            {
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
            routes.push(Route {
                name: r.name.clone(),
                api,
                method,
                path,
                target,
                timeout,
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
        }))
    }
}

#[derive(Debug, Clone)]
struct Api {
    stage: String,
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
    method: Method,
    path: Path,
    target: Target,
    /// How long the gateway waits for the function, in milliseconds.
    timeout: i64,
}

/// A request waiting for the function its route invoked.
#[derive(Debug, Clone)]
struct Pending {
    api: String,
    request_id: String,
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
            |r| (&r.method, &r.path),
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
                let event = pbt_lambda::rest::event(&pbt_lambda::rest::RestRequest {
                    method: &request.method,
                    path: &request.path,
                    headers: &request.headers,
                    body: &request.body,
                    resource: &route.path.to_string(),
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
                    Pending {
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
                self.rest(now, id, &api, request)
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
        _now: i64,
        id: RequestId,
        invoked: Invoked,
        _c: &mut dyn Chooser,
    ) -> Handled {
        let Some(p) = self.pending.remove(&id) else {
            return Handled::Unsupported(format!(
                "an invocation for request {id}, which nothing asked for"
            ));
        };
        let failed = |s: &State| {
            s.gateway_answer(
                &p.api,
                "DEFAULT_5XX",
                502,
                "Internal server error",
                &p.request_id,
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
                    headers.push(("x-amzn-RequestId".into(), p.request_id.clone()));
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
                &p.api,
                "INTEGRATION_TIMEOUT",
                504,
                "Endpoint request timed out",
                &p.request_id,
            ),
        };
        Handled::Answer {
            answer,
            poll: false,
        }
    }

    fn abandon(&mut self, id: RequestId) {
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

    fn advance(&mut self, _now: i64, _c: &mut dyn Chooser) -> Vec<(RequestId, Answer)> {
        Vec::new()
    }

    fn next_deadline(&self) -> Option<i64> {
        None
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
