//! The interface an imitation of infrastructure implements (ADR 0037), with the additions of ADR 0038.
//!
//! An imitation plays one kind of infrastructure, such as a message queue, for the service under test. It
//! is a deterministic state machine: it does no I/O, reads no clock, draws no random values and starts no
//! threads. The framework owns the connections, the clock and every choice. It hands the imitation each
//! request the service sends, decoded by the adapter it is layered on, and the operations a specification
//! performs, and asks it what is due when time passes. Whatever the imitation's contract leaves open, it
//! asks the framework to choose, through a `Chooser`; value 0 is always the well-behaved choice, so that a
//! shrunk failure keeps only the departures it needs (ADR 0025).
//!
//! An imitation is described to the framework by a `Declaration`, as data: its settings, the kinds of
//! resource a specification declares, the operations a specification performs, the observations it reports
//! of what the service did, and its choice points. The framework's own imitations, such as SQS, use this
//! crate and nothing else.
//!
//! One imitation may hand something to another, as an EventBridge rule puts an event in an SQS queue
//! (ADR 0047). A setting names the target, a resource of another dependency or a function, and the
//! imitation returns a `Forward` from `route`; the framework performs it on the target as an operation of
//! the target's own. The target needs nothing for it: anything another producer can do to it, an imitation
//! can do too.
//!
//! An imitation clients connect to, such as API Gateway (ADR 0048), declares entry points, may hold a
//! request while the framework invokes a function through its platform (`Handled::Invoke`, then `resume`)
//! or performs an operation of another imitation (`Handled::Call`, then `called`), and may accept a request's upgrade to a WebSocket, a session it holds (`Handled::Upgrade`). The framework
//! then passes it each message (`message`) and the session's end (`ended`), and sends what it gives from
//! `outgoing` after every call.

use std::collections::BTreeMap;
use std::fmt;

/// A value that crosses the interface: JSON, with durations, and handles for what the imitation names, such
/// as a message.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Val {
    Null,
    Bool(bool),
    Int(i64),
    /// A number with a fraction, as JSON writes it.
    Decimal(String),
    Text(String),
    /// An amount of time, in milliseconds.
    Duration(i64),
    List(Vec<Val>),
    Object(BTreeMap<String, Val>),
    /// Something the imitation names, numbered from 0 in the order it was created within the test case, such
    /// as a message. The declaration says what it is called.
    Handle(u64),
}

impl Val {
    /// The value as JSON text, as a message body that is not text is sent. A handle or a duration has no
    /// form on the wire; the framework's checker keeps them out of bodies.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Val::Null => serde_json::Value::Null,
            Val::Bool(b) => serde_json::Value::Bool(*b),
            Val::Int(n) | Val::Duration(n) => serde_json::Value::from(*n),
            Val::Decimal(d) => serde_json::from_str(d).unwrap_or(serde_json::Value::Null),
            Val::Text(s) => serde_json::Value::String(s.clone()),
            Val::List(items) => serde_json::Value::Array(items.iter().map(Val::to_json).collect()),
            Val::Object(fields) => serde_json::Value::Object(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_json()))
                    .collect(),
            ),
            Val::Handle(n) => serde_json::Value::from(*n),
        }
    }

    /// A JSON value as a `Val`.
    pub fn from_json(json: &serde_json::Value) -> Val {
        match json {
            serde_json::Value::Null => Val::Null,
            serde_json::Value::Bool(b) => Val::Bool(*b),
            serde_json::Value::Number(n) => {
                n.as_i64().map_or(Val::Decimal(n.to_string()), Val::Int)
            }
            serde_json::Value::String(s) => Val::Text(s.clone()),
            serde_json::Value::Array(items) => {
                Val::List(items.iter().map(Val::from_json).collect())
            }
            serde_json::Value::Object(fields) => Val::Object(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), Val::from_json(v)))
                    .collect(),
            ),
        }
    }

    /// A body as a specification reads it: its JSON value when it is JSON, its text otherwise.
    pub fn from_body(body: &str) -> Val {
        serde_json::from_str::<serde_json::Value>(body)
            .map_or_else(|_| Val::Text(body.to_string()), |j| Val::from_json(&j))
    }

    /// The text a value is sent as in a body: text as it is, anything else as JSON.
    pub fn to_body(&self) -> String {
        match self {
            Val::Text(s) => s.clone(),
            other => other.to_json().to_string(),
        }
    }
}

/// The type of a setting, a slot or a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Bool,
    Integer,
    Text,
    Duration,
    /// Text, or a JSON value: a message body.
    Body,
    /// Something the imitation names, such as a message.
    Handle,
    /// A JSON value, written in a specification as a literal, such as an EventBridge rule's pattern.
    Json,
    /// Another resource of the same dependency, of one of the named kinds, written by its name, such as the
    /// bus an EventBridge rule is on (ADR 0047). Given to the imitation as the resource's name.
    Resource(&'static [&'static str]),
    /// A resource of another dependency, of the named imitation and kind, written `<dependency>.<resource>`:
    /// where the imitation forwards to (ADR 0047). Given to the imitation as the text
    /// `<dependency>.<resource>`.
    Reference {
        imitation: &'static str,
        kind: &'static str,
    },
    /// A service on the `lambda` platform, written by its name: a function the imitation forwards to, which
    /// its platform invokes asynchronously (ADR 0047). Given to the imitation as the service's name.
    Function,
}

/// A setting of the imitation or of one of its resources, given in a specification's `dependency` block.
#[derive(Debug, Clone)]
pub struct Setting {
    pub name: &'static str,
    pub ty: Type,
    /// The value when the specification leaves the setting out. `None` with `required` false: the setting
    /// has no value unless given.
    pub default: Option<Val>,
    pub required: bool,
}

/// A kind of resource a specification declares, such as a queue.
#[derive(Debug, Clone)]
pub struct ResourceKind {
    pub name: &'static str,
    pub settings: Vec<Setting>,
    /// What a specification reads as `<dependency>.<resource>`, for messages.
    pub state: &'static str,
    /// The type of that state: a list of bodies, for a queue.
    pub state_type: StateType,
    /// Whether each resource of this kind is an entry point (ADR 0048): clients connect to it, from request
    /// lines as `to <dependency>.<resource>` and from services at `{<dependency>.<resource>}`, and the
    /// framework passes their requests to `handle` with the resource, such as an API of a gateway.
    pub entry: bool,
}

/// The type of a resource's readable state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateType {
    /// A list of bodies.
    Bodies,
}

/// A part of an operation's or an observation's head: what follows its name up to the resource.
#[derive(Debug, Clone)]
pub enum Part {
    /// A fixed word.
    Word(&'static str),
    /// A value the specification gives.
    Slot { name: &'static str, ty: Type },
    /// A value the imitation picks, which the specification names with `new <name>` (ADR 0038, 0040), such
    /// as the message a send creates.
    Binds { name: &'static str, ty: Type },
}

/// A field of an operation, an observation, or a result.
#[derive(Debug, Clone)]
pub struct Field {
    pub name: &'static str,
    pub ty: Type,
    pub required: bool,
}

/// Something a specification does with the infrastructure, written `do <imitation> <name> <head> <place>
/// <dependency>.<resource> [with <field> <value>, …]` (ADR 0040).
#[derive(Debug, Clone)]
pub struct Operation {
    pub name: &'static str,
    pub head: Vec<Part>,
    /// The word before the resource, which says what it is to the operation: `to` a destination, `from` a
    /// source (ADR 0040).
    pub place: &'static str,
    pub fields: Vec<Field>,
    /// Whether it delivers something to the service, such as a message to a consumer (ADR 0038). The
    /// framework chooses such an operation only when `ready` says the contract allows it, and it is the
    /// imitation that picks what is delivered.
    pub delivers: bool,
    /// For an operation that delivers: what the service did with each thing delivered, known once it is
    /// done with the step, such as whether it deleted a message. For one that delivers nothing: what it
    /// answers at once, as `Performed::results`, such as the tokens of a sign-in (ADR 0049).
    pub results: Vec<Field>,
}

/// Something the imitation reports the service did to the infrastructure, which a specification expects as
/// an effect line: `expect <imitation> <name> <head> <place> <dependency>.<resource> [with <field>
/// <pattern>, …]` (ADR 0040).
#[derive(Debug, Clone)]
pub struct Observation {
    pub name: &'static str,
    pub head: Vec<Part>,
    /// The word before the resource, as an operation's is.
    pub place: &'static str,
    pub fields: Vec<Field>,
}

/// A point at which the imitation asks the framework to choose, with what its values mean, for reports.
#[derive(Debug, Clone)]
pub struct ChoicePoint {
    pub name: &'static str,
    pub description: &'static str,
}

/// What an imitation declares.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub name: &'static str,
    /// The adapter it is layered on, whose server direction decodes the service's requests: `http`.
    pub adapter: &'static str,
    /// What its handles are called in reports, such as `message`.
    pub handle: &'static str,
    pub settings: Vec<Setting>,
    pub resources: Vec<ResourceKind>,
    pub operations: Vec<Operation>,
    pub observations: Vec<Observation>,
    pub choice_points: Vec<ChoicePoint>,
}

impl Declaration {
    pub fn resource(&self, kind: &str) -> Option<&ResourceKind> {
        self.resources.iter().find(|r| r.name == kind)
    }

    pub fn operation(&self, name: &str) -> Option<&Operation> {
        self.operations.iter().find(|o| o.name == name)
    }

    pub fn observation(&self, name: &str) -> Option<&Observation> {
        self.observations.iter().find(|o| o.name == name)
    }
}

/// A resource a specification declares, with the settings it gives.
#[derive(Debug, Clone)]
pub struct Resource {
    pub kind: String,
    pub name: String,
    pub settings: Vec<(String, Val)>,
}

/// A request the service sent, decoded by the HTTP adapter's server direction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Whether it came over TLS, to an imitation at an `https://` address (ADR 0049), which the addresses
    /// it gives back keep.
    pub secure: bool,
    /// The entry point the connection reached, a resource whose kind is one (ADR 0048), or `None` for the
    /// imitation's own address.
    pub entry: Option<String>,
    /// Who sent it.
    pub client: Client,
}

/// Who sent a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Client {
    /// A service, or a function.
    Service,
    /// The specification, with a request line that names an entry point (ADR 0048).
    Specification,
}

impl Request {
    /// The first header named `name`, compared without case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// An answer to a request, which the HTTP adapter encodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The framework's number for a request the service sent, unique within a test case.
pub type RequestId = u64;

/// What the imitation does with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handled {
    /// Answer it now. `poll` marks a request that only asked whether there is anything new, such as a short
    /// poll answered with nothing, which does not count as the service being busy.
    Answer { answer: Answer, poll: bool },
    /// Hold it: the contract lets it wait, as a long poll does. It is answered by a later `perform` or
    /// `advance`.
    Held,
    /// The request is outside what the imitation implements. The framework reports it as a finding of its
    /// own, not as a violation of the service's specification, and never answers it with a made-up
    /// success.
    Unsupported(String),
    /// Hold it, and invoke `function`, a service on `lambda` a `Function` setting names, with `payload`,
    /// through its platform (ADR 0048). The framework waits at most `wait` milliseconds, measured on the
    /// host, and then calls `resume` with how the invocation ended, or `Invoked::Late` if it is still
    /// running, which it is left to finish.
    Invoke {
        function: String,
        payload: Vec<u8>,
        wait: i64,
    },
    /// Accept the request's upgrade to a WebSocket, a session the imitation holds (ADR 0048), answering
    /// `101 Switching Protocols` with `headers` besides the upgrade's own. The session's id is the
    /// request's.
    Upgrade { headers: Vec<(String, String)> },
    /// Nothing to answer: a message on a session, or its end, has been dealt with.
    Done,
    /// Hold it, and perform `operation` with `fields` on `resource` of another dependency, a resource a
    /// `Reference` setting names (ADR 0048): an operation that does not involve the service, such as a
    /// user pool's `check` of a token. The framework then calls `called` with its result fields, or why the
    /// target refused it.
    Call {
        dependency: String,
        resource: String,
        operation: String,
        fields: Vec<(String, Val)>,
    },
}

/// The framework's number for a session an imitation holds (ADR 0048): the id of the request that opened
/// it.
pub type SessionId = u64;

/// A message a client sent on a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Text(String),
    Binary(Vec<u8>),
}

/// Something the imitation sends on a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Text(String),
    Binary(Vec<u8>),
    /// Close the session, with a WebSocket close code and a reason. The framework then calls `ended`.
    Close {
        code: u16,
        reason: String,
    },
}

/// How a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// The client closed it, with the close code it gave, if any, or went away without one.
    Client { code: Option<u16> },
    /// The imitation closed it, with `Outgoing::Close`.
    Imitation,
}

/// The choice point the framework draws, for an imitation that declares it, when the specification
/// disconnects a client from one of the imitation's entry points (ADR 0048): the imitation's `ended`
/// reads it from its chooser, where value 1 departs from what the infrastructure usually does, and a
/// report names that departure `DISCONNECT_DEPARTURE`.
pub const DISCONNECT: &str = "disconnect";

/// What a report calls value 1 of `DISCONNECT`.
pub const DISCONNECT_DEPARTURE: &str = "no $disconnect";

/// How an invocation the imitation asked for ended (ADR 0048).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invoked {
    /// The function returned this response.
    Response(Vec<u8>),
    /// The function returned an error, with its body, or the platform stopped it: at its own timeout, or
    /// because its program exited.
    Error(Vec<u8>),
    /// It was still running when the imitation's wait was over.
    Late,
}

/// What an operation did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Performed {
    /// The values of the head's `Binds` slots, in order.
    pub binds: Vec<Val>,
    /// For an operation that delivers: what was delivered, in the order the service gets it.
    pub delivered: Vec<Val>,
    /// Answers now due to held requests.
    pub answers: Vec<(RequestId, Answer)>,
    /// Choice points at which the operation departed from what the infrastructure usually does without a
    /// choice, because the contract left nothing else, such as a message delivered again when no other is
    /// visible, or what a choice made, when every value of it departs, such as a token forged with one
    /// defect or another (ADR 0049). Reports name them as they name departures chosen.
    pub departures: Vec<&'static str>,
    /// For an operation that delivers nothing, its result fields, as the declaration lists them.
    pub results: Vec<(String, Val)>,
}

/// Why an operation was not performed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The specification is wrong whatever the values, such as a send to a FIFO queue without a group.
    Mistake(String),
    /// The infrastructure refuses these values, as it would anyone's, such as an empty message. No other
    /// service could perform the operation with them, so the framework draws others.
    Refused(String),
}

/// Something the service did to the infrastructure, which the specification may expect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    /// The observation's name in the declaration.
    pub name: &'static str,
    pub resource: String,
    pub fields: Vec<(String, Val)>,
}

/// Where a forward goes (ADR 0047).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A resource of another dependency, as a `Reference` setting names it.
    Resource {
        dependency: String,
        resource: String,
    },
    /// A function, as a `Function` setting names it, invoked asynchronously by its platform.
    Function(String),
}

/// Something an imitation hands to another (ADR 0047): one of the target's operations that does not
/// involve the service, such as SQS's `send`, with its fields. For a function, the operation is `invoke`,
/// with the field `event`, the payload. `handle` is the imitation's own handle of what it forwards, which
/// the framework keeps for whatever the target makes of it, so that one event is one handle through every
/// hop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub target: Target,
    pub operation: &'static str,
    pub fields: Vec<(String, Val)>,
    pub handle: u64,
}

impl Target {
    /// The target a `Reference` or `Function` setting's value names.
    pub fn of(setting: &Val) -> Option<Target> {
        let Val::Text(s) = setting else {
            return None;
        };
        Some(match s.split_once('.') {
            Some((d, r)) => Target::Resource {
                dependency: d.to_string(),
                resource: r.to_string(),
            },
            None => Target::Function(s.clone()),
        })
    }
}

/// How an imitation asks the framework to choose.
pub trait Chooser {
    /// A value in `[0, max]` at the point named `point`, which the declaration lists. 0 is the
    /// well-behaved one.
    fn choose(&mut self, point: &'static str, max: u64) -> u64;
}

/// A chooser that always chooses the well-behaved value.
pub struct WellBehaved;

impl Chooser for WellBehaved {
    fn choose(&mut self, _point: &'static str, _max: u64) -> u64 {
        0
    }
}

/// Where a specification puts an imitation, after `at`: where the services reach it in a VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct At {
    pub host: String,
    pub port: u16,
    /// Whether it is served over TLS, at an `https://` address (ADR 0049).
    pub secure: bool,
}

impl At {
    /// The address as a URL's origin: `https://<host>`, or `http://<host>:<port>`, without the scheme's
    /// own port, as a token's issuer is written.
    pub fn origin(&self) -> String {
        let (scheme, default) = if self.secure {
            ("https", 443)
        } else {
            ("http", 80)
        };
        if self.port == default {
            format!("{scheme}://{}", self.host)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// An imitation of one kind of infrastructure.
pub trait Imitation: Send + Sync {
    fn declaration(&self) -> &Declaration;

    /// The state at the start of a test case, given where the specification puts it, the dependency's
    /// settings and its resources, each with the settings the specification gave (the framework fills in
    /// the defaults and checks the types).
    fn create(
        &self,
        at: &At,
        settings: &[(String, Val)],
        resources: &[Resource],
    ) -> Result<Box<dyn Instance>, String>;
}

/// An imitation's state during one test case, and the calls the framework makes on it. Every call that can
/// change something is given the current time on the service's clock, in milliseconds since the Unix
/// epoch.
pub trait Instance: Send + fmt::Debug {
    /// A copy of the state, which the framework keeps to decide what may happen next.
    fn clone_box(&self) -> Box<dyn Instance>;

    /// A request from the service, whose connection reached the imitation at `host` (`<host>:<port>`, as
    /// the service addressed it).
    fn handle(
        &mut self,
        now: i64,
        id: RequestId,
        host: &str,
        request: &Request,
        c: &mut dyn Chooser,
    ) -> Handled;

    /// The service gave up on a held request, by closing its connection.
    fn abandon(&mut self, id: RequestId);

    /// How the invocation that request `id` asked for ended (ADR 0048): what to do with the request now,
    /// as `handle` says, which may be to invoke again.
    fn resume(
        &mut self,
        _now: i64,
        id: RequestId,
        _invoked: Invoked,
        _c: &mut dyn Chooser,
    ) -> Handled {
        Handled::Unsupported(format!(
            "an invocation for request {id}, which nothing asked for"
        ))
    }

    /// The result of the call that request `id` asked for (ADR 0048), or why the target refused it: what to
    /// do with the request now, as `handle` says.
    fn called(
        &mut self,
        _now: i64,
        id: RequestId,
        _result: Result<Vec<(String, Val)>, String>,
        _c: &mut dyn Chooser,
    ) -> Handled {
        Handled::Unsupported(format!("a call for request {id}, which nothing asked for"))
    }

    /// A message a client sent on session `session` (ADR 0048), with a new id `id` for it: what to do with
    /// it, as `handle` says, `Done` when there is nothing to answer.
    fn message(
        &mut self,
        _now: i64,
        _id: RequestId,
        session: SessionId,
        _message: Incoming,
        _c: &mut dyn Chooser,
    ) -> Handled {
        Handled::Unsupported(format!(
            "a message on session {session}, which nothing opened"
        ))
    }

    /// Session `session` has ended (ADR 0048), with a new id `id` for what the imitation does about it, as
    /// `handle` says. The framework calls it once for each session, unless the test case ends first.
    fn ended(
        &mut self,
        _now: i64,
        _id: RequestId,
        _session: SessionId,
        _ending: Ending,
        _c: &mut dyn Chooser,
    ) -> Handled {
        Handled::Done
    }

    /// What the imitation sends on its sessions since the last call, in order (ADR 0048). The framework
    /// calls it after every other call, and drops what it sends on a session that has ended.
    fn outgoing(&mut self) -> Vec<(SessionId, Outgoing)> {
        Vec::new()
    }

    /// Whether the operation `operation`, which delivers, can be performed on `resource` now: the
    /// contract allows a delivery, and there is something to deliver.
    fn ready(&self, operation: &str, resource: &str) -> bool;

    /// One of the imitation's operations, from the specification, with its head's slots and its fields by
    /// name.
    fn perform(
        &mut self,
        now: i64,
        operation: &str,
        resource: &str,
        args: &[(String, Val)],
        c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal>;

    /// The result fields of the delivery of `delivered` by the last `perform` of `operation` that
    /// delivered it, now that the service is done with the step.
    fn results(&self, operation: &str, delivered: &Val) -> Vec<(String, Val)>;

    /// For a search of a specification's model, with no service running (ADR 0077): changes the state as a
    /// service would have that made observation `observation` on `resource`, with its head's slots and its
    /// fields by name as the specification's line gives them; a field the line leaves out is absent.
    /// Returns what the observation's head binds, as `perform` does, or `None` when the imitation cannot,
    /// and the search then stops following the step.
    fn apply_observed(
        &mut self,
        _now: i64,
        _observation: &str,
        _resource: &str,
        _fields: &[(String, Val)],
        _c: &mut dyn Chooser,
    ) -> Option<Performed> {
        None
    }

    /// For a search of a specification's model (ADR 0077): changes the state as a service would have that
    /// was done with `delivered`, which `perform` of `operation` delivered, with the result fields the
    /// specification says it had; a field it leaves out is absent. `None` when the imitation cannot.
    fn apply_handled(
        &mut self,
        _now: i64,
        _operation: &str,
        _delivered: &Val,
        _results: &[(String, Val)],
    ) -> Option<()> {
        None
    }

    /// What is due without a request, now that the time is `now`: answers to held requests, such as a long
    /// poll whose wait has ended, and anything else the contract lets happen by itself.
    fn advance(&mut self, now: i64, c: &mut dyn Chooser) -> Vec<(RequestId, Answer)>;

    /// The earliest time at which something changes by itself, such as a visibility timeout ending.
    fn next_deadline(&self) -> Option<i64>;

    /// Whether the imitation has nothing left to do until time passes or someone acts, such as no message
    /// the service received still waiting to be deleted.
    fn idle(&self) -> bool;

    /// The state of a resource a specification reads, as `<dependency>.<resource>`.
    fn read(&self, resource: &str) -> Val;

    /// The fields of the operation that put thing `handle`, as a specification would write them in that
    /// operation's line, such as an event's `source`, `detail_type` and `detail`, so that a delivery line
    /// can read what it delivers (ADR 0062). `None` for a handle the imitation has not made.
    fn put(&self, _handle: u64) -> Option<Vec<(String, Val)>> {
        None
    }

    /// The observations since the last call.
    fn observations(&mut self) -> Vec<Observed>;

    /// What the imitation hands to other dependencies now, in order (ADR 0047). The framework calls it at
    /// the start of every step, so that what the service did during one step reaches its targets before
    /// the next, and performs each forward on its target. Its choices, such as an event routed twice, are
    /// the test case's.
    fn route(&mut self, _now: i64, _c: &mut dyn Chooser) -> Vec<Forward> {
        Vec::new()
    }

    /// The imitation as `Any`, for a framework that knows its type: one the framework implements itself,
    /// such as a dependency imitated from its specification (ADR 0031). `None` for any other.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

impl Clone for Box<dyn Instance> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}
