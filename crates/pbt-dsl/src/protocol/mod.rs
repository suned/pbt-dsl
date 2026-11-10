//! Protocol adapters (ADR 0026, 0032). An adapter is described to the framework, and called by it, only
//! through data: a declaration of its request form, fields and settings; a check of a request's constants
//! when the specification is loaded; and encoding and decoding, without I/O of its own. The framework keeps
//! the parser, the connections and the timeouts. A layered adapter, such as GraphQL on HTTP, turns its
//! fields into the fields of the adapter beneath it and never sees bytes.
//!
//! A request may instead open a session that stays open across actions, such as a GraphQL subscription
//! (ADR 0034). The adapter then gives a codec with state, which the framework keeps and feeds the bytes it
//! reads; the codec says what they hold and what to send back, and still does no I/O.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use serde_json::Value as Json;

use crate::value::Value;

pub mod graphql;
pub mod http;
pub mod websocket;

/// The type of a slot in a request's head, or of a request's or a response's field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    Integer,
    Text,
    /// Text whose `{…}` values are percent-encoded, as in an HTTP path.
    Path,
    /// Text, or a JSON value: an HTTP body.
    Body,
    /// A JSON value.
    Json,
    /// Header names to text. A pattern lists headers that must be present, names compared without case.
    Headers,
    /// An open session, such as a subscription (ADR 0034): named with `new` (ADR 0040), never sent.
    Handle,
}

/// A part of a request's head: what follows `request <protocol>` up to `on`.
#[derive(Debug, Clone)]
pub enum HeadPart {
    /// A fixed word. No built-in protocol has one yet; it is part of the interface for those that will.
    #[allow(dead_code)]
    Word(String),
    /// One word of a fixed set, such as an HTTP method.
    Choice { name: String, words: Vec<String> },
    /// A value. A constant is a literal, known when the specification is loaded, which the adapter checks.
    Slot {
        name: String,
        ty: FieldType,
        constant: bool,
    },
}

/// A response field.
#[derive(Debug, Clone)]
pub struct ResponseField {
    pub name: String,
    pub ty: FieldType,
    /// The value an `expect` line expects when it leaves the field out; `None` when the field is then not
    /// checked (ADR 0032).
    pub left_out: Option<Json>,
}

/// A setting, given a value in a `protocol` block.
#[derive(Debug, Clone)]
pub struct Setting {
    pub name: String,
    /// Whether the value names a file, relative to the specification, which the framework reads.
    pub file: bool,
    pub default: Option<String>,
}

/// What an adapter declares.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub name: String,
    pub head: Vec<HeadPart>,
    pub request_fields: Vec<(String, FieldType)>,
    pub response_fields: Vec<ResponseField>,
    pub settings: Vec<Setting>,
    /// The adapter this one is carried by, if any.
    pub beneath: Option<String>,
    /// What a request that opens a session has, for a protocol whose requests can (ADR 0034).
    pub session: Option<SessionDeclaration>,
}

/// What an adapter declares of the sessions its requests can open (ADR 0034).
#[derive(Debug, Clone)]
pub struct SessionDeclaration {
    /// What a session is called, such as `subscription`: the opening's field that holds its handle, and
    /// how reports show handles.
    pub handle: String,
    /// The fields of an opening's response, in place of the protocol's response fields: the handle, of type
    /// `Handle`, and what a refusal has.
    pub opening_fields: Vec<ResponseField>,
    /// The fields of an event, and of the end of a session by the service.
    pub event_fields: Vec<ResponseField>,
    pub end_fields: Vec<ResponseField>,
    /// Whether the service acknowledges an opening. When it does not, the line that binds the handle states
    /// with `within` how long the session may take to come into effect.
    pub acknowledged: bool,
}

impl Declaration {
    /// The protocol's request line, as messages show it.
    pub fn form(&self) -> String {
        let mut s = format!("do {}", self.name);
        for part in &self.head {
            s.push(' ');
            match part {
                HeadPart::Word(w) => s.push_str(w),
                HeadPart::Choice { name, .. } | HeadPart::Slot { name, .. } => {
                    s.push_str(&format!("<{name}>"));
                }
            }
        }
        s.push_str(" to <service>.<port>");
        if !self.request_fields.is_empty() {
            let fields: Vec<String> = self
                .request_fields
                .iter()
                .map(|(f, _)| format!("{f} …"))
                .collect();
            s.push_str(&format!(" [with {}]", fields.join(", ")));
        }
        s
    }

    pub fn response_field(&self, name: &str) -> Option<&ResponseField> {
        self.response_fields.iter().find(|f| f.name == name)
    }

    /// The names of the response fields, for messages: "`a`, `b` and `c`".
    pub fn response_names(&self) -> String {
        names(self.response_fields.iter().map(|f| f.name.as_str()))
    }

    /// The names of the request fields, for messages.
    pub fn request_names(&self) -> String {
        names(self.request_fields.iter().map(|(f, _)| f.as_str()))
    }
}

/// "`a`, `b` and `c`".
pub fn names(items: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let items: Vec<String> = items
        .into_iter()
        .map(|s| format!("`{}`", s.as_ref()))
        .collect();
    match items.as_slice() {
        [] => "none".into(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// A value of a request, as an adapter receives it.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Word(String),
    Integer(i64),
    Text(String),
    Json(Json),
    Headers(Vec<(String, String)>),
}

/// The values of the settings a specification gives, with each file setting's contents in place of its
/// name, and the defaults for those it does not give.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings(pub BTreeMap<String, String>);

impl Settings {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }
}

/// What the checker passes an adapter about one request.
pub struct CheckRequest<'a> {
    /// Each constant of the head, by slot name.
    pub constants: Vec<(&'a str, &'a str)>,
    /// Each request field given, with its keys when it is an object written out.
    pub fields: Vec<(&'a str, Option<Vec<&'a str>>)>,
}

/// Where a problem an adapter found is.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// A range of bytes in a constant.
    Constant { slot: String, at: Range<usize> },
    /// A request field, or one of its keys.
    Field { name: String, key: Option<String> },
    /// A setting's value.
    Setting(String),
    /// The request as a whole.
    Request,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    pub place: Place,
    pub message: String,
}

/// The shape of a response field's value, as far as a request determines it (ADR 0032).
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A value without fields, such as text or an integer.
    Leaf {
        nullable: bool,
    },
    /// An object. When `exact`, it always has exactly these fields; otherwise it has some of them.
    Object {
        nullable: bool,
        fields: Vec<(String, Shape)>,
        exact: bool,
    },
    List {
        nullable: bool,
        element: Box<Shape>,
    },
}

/// What an adapter's check found.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    pub problems: Vec<Problem>,
    pub shapes: Vec<(String, Shape)>,
    /// Whether the request opens a session (ADR 0034). `shapes` are then those of its events' fields.
    pub opens: bool,
}

/// What a session's codec found in the bytes it was given (ADR 0034).
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Bytes to send to the service, such as the next step of a handshake or a reply to a ping.
    Send(Vec<u8>),
    /// The service acknowledged the opening, for a protocol that does. No built-in protocol does yet; it is
    /// part of the interface for those that will.
    #[allow(dead_code)]
    Opened,
    /// An event, as the declared event fields.
    Event(Vec<(String, Value)>),
    /// The service ended the session, as the declared end fields. Nothing more is read from it.
    End(Vec<(String, Value)>),
}

/// The codec of one open session (ADR 0034): it holds the protocol's state, such as a handshake's step or a
/// message split across reads. The framework keeps it with the connection, sends what it gives, and feeds
/// it everything it reads, in order. It does no I/O, reads no clock and draws nothing at random.
pub trait Session: Send {
    /// The bytes to send once the connection is open.
    fn start(&mut self) -> Vec<u8>;

    /// What the bytes read hold, given in the order they were read.
    fn read(&mut self, bytes: &[u8]) -> Vec<Message>;

    /// The service closed the connection: how the session ends, unless it has already.
    fn closed(&mut self) -> Vec<Message>;

    /// The bytes that end the session from the client's side, as `close` does.
    fn close(&mut self) -> Vec<u8>;

    /// The bytes that close the connection from the client's side without ending the session first, as
    /// `disconnect` does (ADR 0048), after which nothing more is read.
    fn disconnect(&mut self) -> Vec<u8>;

    /// The opening's time is up: how the session ends if it could not have come into effect by now, such as
    /// a WebSocket on which the service never acknowledged the connection (ADR 0034).
    fn expired(&mut self) -> Option<Message> {
        None
    }

    /// The opening's response fields when the session came into effect, with `handle` for it.
    fn opened(&self, handle: Value) -> Vec<(String, Value)>;

    /// The opening's response fields when the service ended the session before it came into effect: from
    /// the events it sent first, if any, and the end.
    fn refused(
        &self,
        events: &[Vec<(String, Value)>],
        end: &[(String, Value)],
    ) -> Vec<(String, Value)>;
}

/// What encoding a request gives: bytes to send, or the request fields of the adapter beneath.
pub enum Encoded {
    Bytes(Vec<u8>),
    Lower(Vec<(String, Arg)>),
}

/// What decoding a response starts from: bytes read, or the response fields of the adapter beneath.
pub enum Received<'a> {
    Bytes(&'a [u8]),
    Lower(Vec<(String, Value)>),
}

/// A protocol adapter.
pub trait Adapter: Send + Sync {
    fn declaration(&self) -> &Declaration;

    /// Checks a request when the specification is loaded.
    fn check(&self, request: &CheckRequest, settings: &Settings) -> Checked {
        let _ = (request, settings);
        Checked::default()
    }

    /// Checks the settings, once per specification.
    fn check_settings(&self, settings: &Settings) -> Vec<Problem> {
        let _ = settings;
        Vec::new()
    }

    /// Encodes a request: the head's values and the fields given, by name.
    fn encode(&self, args: &[(String, Arg)], settings: &Settings) -> Encoded;

    /// For an adapter that reads bytes: where the response in `raw` ends, if that is known yet.
    fn complete(&self, raw: &[u8]) -> Option<usize> {
        let _ = raw;
        None
    }

    /// Decodes a response into the declared response fields, or says why it is not one.
    fn decode(&self, received: Received) -> Result<Vec<(String, Value)>, String>;

    /// For the other direction, a request the service sends (ADR 0021, 0026): where it ends in `raw`, once
    /// all of it has been read. When `closed`, the service has closed its side, so `raw` is all there is.
    /// `None` from an adapter that does not read requests.
    fn request_end(&self, raw: &[u8], closed: bool) -> Option<usize> {
        let _ = (raw, closed);
        None
    }

    /// Decodes a request the service sent into the declared request fields, with the head's values first.
    fn decode_request(&self, raw: &[u8]) -> Result<Vec<(String, Value)>, String> {
        let _ = raw;
        Err(format!(
            "`{}` does not read requests",
            self.declaration().name
        ))
    }

    /// Encodes the answer to a request the service sent, from the response fields given.
    fn encode_answer(&self, fields: &[(String, Arg)]) -> Vec<u8> {
        let _ = fields;
        Vec::new()
    }

    /// The codec of a session opened by a request that the check found opens one (ADR 0034).
    fn open(&self, args: &[(String, Arg)], settings: &Settings) -> Box<dyn Session> {
        let _ = (args, settings);
        unreachable!("`{}` opens no sessions", self.declaration().name)
    }
}

/// The framework's side of a connection the service opens to a destination it expects (ADR 0021): the
/// network keeps the connection and asks this when the request is complete and what to answer, and the
/// protocol's adapter reads and writes it (ADR 0026). Every request is answered `204 No Content`.
struct Answering(&'static dyn Adapter);

impl pbt_runner::Server for Answering {
    fn request_end(&self, read: &[u8], closed: bool) -> Option<usize> {
        self.0.request_end(read, closed)
    }

    fn answer(&self, request: &[u8]) -> (pbt_runner::Received, Vec<u8>) {
        let received = match self.0.decode_request(request) {
            Ok(fields) => {
                let text = |name: &str| match fields.iter().find(|(n, _)| n == name) {
                    Some((_, Value::Text(t))) => t.clone(),
                    _ => String::new(),
                };
                let headers = match fields.iter().find(|(n, _)| n == "headers") {
                    Some((_, Value::Object(h))) => {
                        h.iter().map(|(k, v)| (k.clone(), v.to_text())).collect()
                    }
                    _ => Vec::new(),
                };
                pbt_runner::Received::Http {
                    method: text("METHOD"),
                    path: text("path"),
                    headers,
                    body: text("body").into_bytes(),
                }
            }
            Err(_) => pbt_runner::Received::Bytes(request.to_vec()),
        };
        let answer = self
            .0
            .encode_answer(&[("status".to_string(), Arg::Integer(204))]);
        (received, answer)
    }
}

/// The framework's side of connections to a destination that speaks `protocol`, for the network to use.
pub fn server(protocol: &str) -> Option<std::sync::Arc<dyn pbt_runner::Server>> {
    let adapter = adapter(protocol)?;
    Some(std::sync::Arc::new(Answering(adapter)))
}

static ADAPTERS: LazyLock<Vec<Box<dyn Adapter>>> = LazyLock::new(|| {
    vec![
        Box::new(http::Http::new()) as Box<dyn Adapter>,
        Box::new(graphql::Graphql::new()),
    ]
});

/// The protocols the framework ships.
pub fn adapters() -> impl Iterator<Item = &'static dyn Adapter> {
    ADAPTERS.iter().map(|a| a.as_ref())
}

/// The adapter for a protocol, by name.
pub fn adapter(name: &str) -> Option<&'static dyn Adapter> {
    adapters().find(|a| a.declaration().name == name)
}

/// The known protocols and their request lines, for messages.
pub fn known() -> String {
    adapters()
        .map(|a| format!("`{}`", a.declaration().form()))
        .collect::<Vec<_>>()
        .join(", ")
}
