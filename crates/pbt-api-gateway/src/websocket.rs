//! A WebSocket API (ADR 0048): its connections, the routes their messages take, and the Management API at
//! the API's own address, through which functions post to a connection, describe it and delete it.

use pbt_imitation::{
    Answer, Chooser, Ending, Handled, Incoming, Invoked, Outgoing, Request, RequestId, SessionId,
};
use pbt_lambda::websocket::{self as events, Event};
use serde_json::{Value, json};

use crate::{ApiKind, Pending, RouteKey, State, Target};

/// How long a connection may go without a message from its client before the gateway closes it.
const IDLE: i64 = 10 * 60 * 1000;

/// How long a connection may be open before the gateway closes it.
const LIFETIME: i64 = 2 * 60 * 60 * 1000;

/// The largest message a client may send.
const LARGEST_MESSAGE: usize = 128 * 1024;

/// One client's connection to a WebSocket API.
#[derive(Debug, Clone)]
pub(crate) struct Connection {
    api: String,
    domain: String,
    /// The framework's session, once the upgrade is accepted.
    session: Option<SessionId>,
    connected_at: i64,
    last_active: i64,
    state: Phase,
    user_agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    /// Waiting for `$connect`.
    Connecting,
    Open,
    /// The gateway is closing it, with this code and reason: nothing more is sent on it.
    Closing {
        code: u16,
        reason: String,
    },
}

impl Connection {
    /// When the gateway closes it if nothing happens first.
    pub(crate) fn deadline(&self) -> Option<i64> {
        (self.state == Phase::Open)
            .then(|| (self.last_active + IDLE).min(self.connected_at + LIFETIME))
    }
}

/// A Management API answer with a JSON body.
fn json_answer(status: u16, body: Value, request_id: &str) -> Answer {
    Answer {
        status,
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("x-amzn-RequestId".into(), request_id.into()),
        ],
        body: body.to_string().into_bytes(),
    }
}

/// The Management API's answer for a connection that is not open: `410` `GoneException`.
fn gone(request_id: &str) -> Handled {
    let mut answer = json_answer(410, json!({"message": null}), request_id);
    answer
        .headers
        .push(("x-amzn-ErrorType".into(), "GoneException".into()));
    Handled::Answer {
        answer,
        poll: false,
    }
}

fn answered(answer: Answer) -> Handled {
    Handled::Answer {
        answer,
        poll: false,
    }
}

/// The time `millis` since the Unix epoch as the Management API writes one: `2030-01-01T00:00:00.000Z`.
fn iso(millis: i64) -> String {
    let secs = millis.div_euclid(1000);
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
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        millis.rem_euclid(1000)
    )
}

impl State {
    /// A request to a WebSocket API's address: the Management API, on `/@connections/{id}` with or
    /// without the stage before it, or an upgrade to a WebSocket.
    pub(crate) fn websocket(
        &mut self,
        now: i64,
        id: RequestId,
        api: &str,
        request: &Request,
    ) -> Handled {
        let path = request.path.split('?').next().unwrap_or_default();
        let stage = format!("/{}", self.apis[api].stage);
        let path = path.strip_prefix(&stage).unwrap_or(path);
        if let Some(connection) = path.strip_prefix("/@connections/") {
            let connection = pbt_lambda::url::percent_decode(connection);
            return self.management(now, api, &request.method, &connection, &request.body);
        }
        let upgrade = request
            .header("Upgrade")
            .is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
        if !upgrade {
            return Handled::Unsupported(format!(
                "{} {} to the WebSocket API `{api}`, which is neither an upgrade to a WebSocket nor the Management API's `/@connections/{{id}}`",
                request.method, request.path
            ));
        }
        self.connect(now, id, api, request)
    }

    /// An upgrade: a new connection, which `$connect` accepts or refuses.
    fn connect(&mut self, now: i64, id: RequestId, api: &str, request: &Request) -> Handled {
        self.connections_made += 1;
        let connection = format!("pbt{:09}=", self.connections_made);
        let host = request.header("Host").unwrap_or_default();
        let domain = host.rsplit_once(':').map_or(host, |(h, _)| h).to_string();
        self.connections.insert(
            connection.clone(),
            Connection {
                api: api.to_string(),
                domain,
                session: None,
                connected_at: now,
                last_active: now,
                state: Phase::Connecting,
                user_agent: request.header("User-Agent").map(str::to_string),
            },
        );
        let Some((function, wait)) = self.function_of(api, "$connect") else {
            return self.accept(id, &connection, Vec::new());
        };
        let headers: Vec<(String, String)> = request
            .headers
            .iter()
            .filter(|(n, _)| !n.eq_ignore_ascii_case("Sec-WebSocket-Key"))
            .cloned()
            .collect();
        let payload = self.event(
            &connection,
            &Event::Connect {
                path: &request.path,
                headers: &headers,
            },
            now,
        );
        self.pending.insert(id, Pending::Connect { connection });
        Handled::Invoke {
            function,
            payload,
            wait,
        }
    }

    /// The function a WebSocket API's route invokes, and how long the gateway waits for it.
    fn function_of(&self, api: &str, key: &str) -> Option<(String, i64)> {
        self.routes.iter().find_map(|r| match (&r.key, &r.target) {
            (RouteKey::WebSocket(k), Target::Function(f)) if r.api == api && k == key => {
                Some((f.clone(), r.timeout))
            }
            _ => None,
        })
    }

    fn event(&mut self, connection: &str, event: &Event, now: i64) -> Vec<u8> {
        let request_id = self.request_id();
        let c = &self.connections[connection];
        let api = &self.apis[&c.api];
        events::event(
            &events::Connection {
                id: connection,
                api_id: &c.api,
                stage: &api.stage,
                domain: &c.domain,
                connected_at: c.connected_at,
            },
            event,
            &request_id,
            now,
        )
        .to_string()
        .into_bytes()
    }

    fn accept(
        &mut self,
        id: RequestId,
        connection: &str,
        headers: Vec<(String, String)>,
    ) -> Handled {
        let c = self.connections.get_mut(connection).expect("a connection");
        c.state = Phase::Open;
        c.session = Some(id);
        self.sessions.insert(id, connection.to_string());
        Handled::Upgrade { headers }
    }

    /// How `$connect` ended: the upgrade is accepted on a `2xx`, and refused with any other status.
    pub(crate) fn connected(
        &mut self,
        _now: i64,
        id: RequestId,
        connection: String,
        invoked: Invoked,
    ) -> Handled {
        let (status, headers) = match invoked {
            Invoked::Response(raw) => events::connect_response(&raw),
            Invoked::Error(_) => (502, Vec::new()),
            Invoked::Late => (504, Vec::new()),
        };
        if (200..300).contains(&status) {
            return self.accept(id, &connection, headers);
        }
        self.connections.remove(&connection);
        let request_id = self.request_id();
        let message = match status {
            502 => "Internal server error",
            504 => "Endpoint request timed out",
            _ => "Forbidden",
        };
        answered(json_answer(
            status,
            json!({"message": message}),
            &request_id,
        ))
    }

    /// A message from a client: the route its route selection expression picks, or `$default`.
    pub(crate) fn on_message(
        &mut self,
        now: i64,
        id: RequestId,
        session: SessionId,
        message: Incoming,
    ) -> Handled {
        let Some(connection) = self.sessions.get(&session).cloned() else {
            return Handled::Done;
        };
        let c = self.connections.get_mut(&connection).expect("a connection");
        if c.state != Phase::Open {
            return Handled::Done;
        }
        c.last_active = now;
        let api = c.api.clone();
        let (body, text) = match &message {
            Incoming::Text(t) => (t.as_bytes().to_vec(), true),
            Incoming::Binary(b) => (b.clone(), false),
        };
        if body.len() > LARGEST_MESSAGE {
            self.close(&connection, 1009, "Message too big");
            return Handled::Done;
        }
        let ApiKind::WebSocket { selection } = &self.apis[&api].kind else {
            unreachable!("a WebSocket API's connection")
        };
        let selected = text
            .then(|| serde_json::from_slice::<Value>(&body).ok())
            .flatten()
            .and_then(|v| {
                selection
                    .iter()
                    .try_fold(v, |v, k| v.get(k).cloned())
                    .and_then(|v| v.as_str().map(str::to_string))
            });
        let route = selected
            .and_then(|key| {
                self.routes.iter().find(|r| {
                    r.api == api
                        && r.key == RouteKey::WebSocket(key.clone())
                        && !key.starts_with('$')
                })
            })
            .or_else(|| {
                self.routes
                    .iter()
                    .find(|r| r.api == api && r.key == RouteKey::WebSocket("$default".into()))
            })
            .cloned();
        let request_id = self.request_id();
        let Some(route) = route else {
            // No route takes it: the gateway says so to the client, as API Gateway does.
            self.send_error(&connection, "Forbidden", &request_id);
            return Handled::Done;
        };
        let (RouteKey::WebSocket(key), Target::Function(function)) = (&route.key, &route.target)
        else {
            unreachable!("a WebSocket API's route invokes a function")
        };
        let message_id = format!("m{}", self.requests);
        let payload = self.event(
            &connection,
            &Event::Message {
                route_key: key,
                message_id: &message_id,
                body: &body,
                text,
            },
            now,
        );
        self.pending.insert(
            id,
            Pending::Message {
                connection,
                respond: route.respond,
                request_id,
            },
        );
        Handled::Invoke {
            function: function.clone(),
            payload,
            wait: route.timeout,
        }
    }

    /// How a message's function ended: its result goes to the client on a route with `respond`, and a
    /// failure always does, as API Gateway's error message.
    pub(crate) fn answered(
        &mut self,
        connection: &str,
        respond: bool,
        request_id: &str,
        invoked: Invoked,
    ) -> Handled {
        match invoked {
            Invoked::Response(raw) if respond => {
                let body = events::route_response(&raw);
                self.send(connection, body);
            }
            Invoked::Response(_) => {}
            Invoked::Error(_) => self.send_error(connection, "Internal server error", request_id),
            Invoked::Late => {
                self.send_error(connection, "Endpoint request timed out", request_id);
            }
        }
        Handled::Done
    }

    /// Sends `body` on an open connection, as text when it is.
    fn send(&mut self, connection: &str, body: Vec<u8>) -> bool {
        let Some(c) = self.connections.get(connection) else {
            return false;
        };
        let (Phase::Open, Some(session)) = (&c.state, c.session) else {
            return false;
        };
        let out = match String::from_utf8(body) {
            Ok(t) => Outgoing::Text(t),
            Err(e) => Outgoing::Binary(e.into_bytes()),
        };
        self.outgoing.push((session, out));
        true
    }

    fn send_error(&mut self, connection: &str, message: &str, request_id: &str) {
        let body = json!({"message": message, "connectionId": connection, "requestId": request_id});
        self.send(connection, body.to_string().into_bytes());
    }

    /// Closes an open connection from the gateway's side.
    fn close(&mut self, connection: &str, code: u16, reason: &str) {
        let Some(c) = self.connections.get_mut(connection) else {
            return;
        };
        let (Phase::Open, Some(session)) = (&c.state, c.session) else {
            return;
        };
        c.state = Phase::Closing {
            code,
            reason: reason.to_string(),
        };
        self.outgoing.push((
            session,
            Outgoing::Close {
                code,
                reason: reason.to_string(),
            },
        ));
    }

    /// A session's end: `$disconnect` is invoked, unless the `disconnect` choice leaves it out.
    pub(crate) fn on_end(
        &mut self,
        now: i64,
        id: RequestId,
        session: SessionId,
        ending: Ending,
        c: &mut dyn Chooser,
    ) -> Handled {
        let Some(connection) = self.sessions.remove(&session) else {
            return Handled::Done;
        };
        let Some(conn) = self.connections.get(&connection) else {
            return Handled::Done;
        };
        let (status, reason) = match (&conn.state, ending) {
            (Phase::Closing { code, reason }, _) => (*code, reason.clone()),
            (_, Ending::Client { code: Some(code) }) => (code, String::new()),
            _ => (1006, "Connection closed abnormally".to_string()),
        };
        let api = conn.api.clone();
        let left_out = c.choose(pbt_imitation::DISCONNECT, 1) == 1;
        let disconnect = self.function_of(&api, "$disconnect");
        let handled = match disconnect {
            Some((function, wait)) if !left_out => {
                let payload = self.event(
                    &connection,
                    &Event::Disconnect {
                        status,
                        reason: &reason,
                    },
                    now,
                );
                self.pending.insert(id, Pending::Disconnect);
                Handled::Invoke {
                    function,
                    payload,
                    wait,
                }
            }
            _ => Handled::Done,
        };
        self.connections.remove(&connection);
        handled
    }

    /// The Management API: `POST` sends the body to the connection's client, `GET` describes the
    /// connection, and `DELETE` closes it. A connection that is not open is gone.
    fn management(
        &mut self,
        _now: i64,
        api: &str,
        method: &str,
        connection: &str,
        body: &[u8],
    ) -> Handled {
        let request_id = self.request_id();
        let open = self
            .connections
            .get(connection)
            .filter(|c| c.api == api && c.state == Phase::Open)
            .cloned();
        let Some(c) = open else {
            return match method {
                "POST" | "GET" | "DELETE" => gone(&request_id),
                _ => self.not_management(method, connection),
            };
        };
        match method {
            "POST" => {
                self.send(connection, body.to_vec());
                answered(Answer {
                    status: 200,
                    headers: vec![("x-amzn-RequestId".into(), request_id)],
                    body: Vec::new(),
                })
            }
            "GET" => answered(json_answer(
                200,
                json!({
                    "ConnectedAt": iso(c.connected_at),
                    "Identity": {"SourceIp": "127.0.0.1", "UserAgent": c.user_agent},
                    "LastActiveAt": iso(c.last_active),
                }),
                &request_id,
            )),
            "DELETE" => {
                self.close(connection, 1000, "");
                answered(Answer {
                    status: 204,
                    headers: vec![("x-amzn-RequestId".into(), request_id)],
                    body: Vec::new(),
                })
            }
            _ => self.not_management(method, connection),
        }
    }

    fn not_management(&self, method: &str, connection: &str) -> Handled {
        Handled::Unsupported(format!(
            "{method} /@connections/{connection}: the Management API has POST, GET and DELETE"
        ))
    }

    /// Closes the connections that have been idle, or open, for too long by `now`.
    pub(crate) fn expire(&mut self, now: i64) {
        let due: Vec<String> = self
            .connections
            .iter()
            .filter(|(_, c)| c.deadline().is_some_and(|d| d <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for connection in due {
            self.close(&connection, 1001, "Going away");
        }
    }

    /// A client gave up on an upgrade before `$connect` was done.
    pub(crate) fn abandoned(&mut self, id: RequestId) {
        if let Some(Pending::Connect { connection }) = self.pending.remove(&id) {
            self.connections.remove(&connection);
        }
    }
}
