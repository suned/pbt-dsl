//! Runs a checked specification as a state machine for the runtime (`pbt_runtime::stateful`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pbt_runner::{Effect, FileChange, IO_TIMEOUT, Received, Sut};
use pbt_runtime::stateful::{StateMachine, Written};
use pbt_runtime::{Choices, Kind, Violation};

use serde_json::Value as Json;

use crate::check::{
    self, ActionDef, DependencyDef, Destination, EffectDef, EffectDefKind, HeadValue, InvariantDef,
    PathPattern, Program, RandomDef, RequestDef, Scalar, ServiceConfig, Update,
};
use crate::diag::{self, Diagnostic};
use crate::infra::{self, Infra};
use crate::parser;
use crate::protocol::{self, Adapter, Arg, Encoded, FieldType, ResponseField, http};
use crate::random;
use crate::sessions::{Event, Opening, Sessions};
use crate::syntax::{BinOp, Binder, Expr, ExprKind, Form, NOW, StrPart};
use crate::value::{self, Value};
use pbt_imitation::Performed;
use pbt_imitation::{Chooser, Instance, Refusal, Val};

mod live;
mod model_search;
pub use model_search::ModelBreak;
mod spec_imitation;

use live::{Exchanged, exchanged};
pub(crate) use spec_imitation::SpecImitation;

/// The time every test case starts at: 2030-01-01 00:00:00 UTC, in milliseconds (ADR 0020).
pub const START: i64 = 1_893_456_000_000;

/// A loaded and checked specification.
#[derive(Debug, Clone)]
pub struct Spec {
    program: Program,
    /// The file's name and text, for reports that name its lines (ADR 0056).
    name: String,
    src: String,
    /// How many test cases applied each rule, over the run's test cases that finished (ADR 0056). Shared by
    /// every copy.
    reached: std::sync::Arc<std::sync::Mutex<Reached>>,
    /// The paths a search of the model found, and how their replays went (ADR 0058). Shared by every copy.
    planning: std::sync::Arc<std::sync::Mutex<model_search::Planning>>,
    /// The outputs of the run dependencies' setups, by `<dependency>.<output>`, once they have run
    /// (ADR 0045). The same for the whole run.
    outputs: std::sync::OnceLock<BTreeMap<String, Value>>,
    /// The run's certificate authority, and the server of each dependency at an `https://` address, by its
    /// index (ADR 0049), made when first needed. The same for the whole run, and for every copy.
    tls: std::sync::Arc<std::sync::OnceLock<Result<Tls, String>>>,
    /// For several specifications run together, each of them, in the order named (ADR 0063).
    members: Vec<crate::together::Member>,
}

/// The run's certificate authority, and what it signed.
struct Tls {
    authority: pbt_tls::Authority,
    servers: Vec<Option<pbt_tls::Server>>,
}

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tls")
    }
}

/// One action with its drawn arguments: what a test case is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub action: String,
    pub args: Vec<(String, Value)>,
    index: usize,
    /// The model's `now` when the action was chosen, to which the service's clock is set (ADR 0020).
    now: i64,
    /// For an action that a dependency delivers to, what the imitation chose (ADR 0038).
    pub delivery: Option<Delivery>,
    /// For a request to a function URL, whether the function starts a new execution environment first,
    /// as Lambda may before any invocation (ADR 0043).
    pub new_environment: bool,
    /// The choices the imitations made routing what they held for others at the start of the step
    /// (ADR 0047), which they make again when the step runs.
    pub routing: Vec<u64>,
    /// For an operation that delivers nothing, the choices its imitation made when the step was drawn,
    /// which it makes again when the step runs, and what they did, for the report, such as
    /// `forged: alg none` (ADR 0049).
    pub chosen: Vec<u64>,
    pub departures: Vec<&'static str>,
    /// For an action that disconnects a client from an imitation's entry point, the imitation's
    /// `disconnect` choice (ADR 0048).
    pub disconnect: u64,
    /// For a step in which a dependency imitated from a specification sends what it owes, the
    /// dependency's index and the obligation's number (ADR 0052).
    pub owed: Option<(usize, usize)>,
    /// For the block after the service's `eventually … from` line that such a step meets, its index in
    /// the reactions (ADR 0052).
    reaction: Option<usize>,
    /// For an action a dependency delivers to, what it delivers, as the model holds it (ADR 0038).
    delivered: Option<Value>,
    /// Whether no action takes what is delivered, which breaks what its consumer relies on (ADR 0062).
    untaken: bool,
    /// For a step in which a consumer of a dependency imitated from its specification takes what reached
    /// its queue, what the step does (ADR 0061).
    imitated: Option<Imitated>,
    /// For each handle among the arguments and what is delivered, the fields of the operation that put
    /// the thing, when the step was drawn: what the handle means, which its number does not keep once an
    /// earlier step is deleted (ADR 0068).
    contents: Vec<(Value, Vec<(String, Val)>)>,
}

/// A delivery to a consumer of a dependency imitated from its specification (ADR 0061): from a resource of
/// the run's dependencies, with the choices its imitation made taking the message, to the consumer that
/// takes it, if one does, with the action's arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Imitated {
    dependency: usize,
    resource: String,
    take: Vec<u64>,
    consumer: Option<(usize, Vec<(String, Value)>)>,
}

/// A delivery an imitation chose when the step was drawn (ADR 0038): the choices it made, which it makes
/// again when the step runs, and what else it delivered in the same step, each to the action that handles
/// it, in the order the service gets them.
#[derive(Debug, Clone, PartialEq)]
pub struct Delivery {
    choices: Vec<u64>,
    /// The function an event source invokes with the delivery starts a new execution environment first
    /// (ADR 0043).
    new_environment: Option<String>,
    /// The choice points at which the imitation departed from the well-behaved choice, in order, for the
    /// report, such as `redelivery`.
    pub departures: Vec<&'static str>,
    pub more: Vec<Call>,
}

impl Call {
    /// The argument `name`.
    pub fn arg(&self, name: &str) -> Option<&Value> {
        self.args.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// The argument `name`, if it is text.
    pub fn text_arg(&self, name: &str) -> Option<&str> {
        self.args.iter().find_map(|(n, v)| match v {
            Value::Text(s) if n == name => Some(s.as_str()),
            _ => None,
        })
    }
}

/// The model during a test case.
#[derive(Debug, Clone)]
pub struct Model {
    state: BTreeMap<String, Value>,
    /// The values drawn so far from each `random` definition, for `earlier`. Generation state, not part
    /// of the specification's model.
    drawn: Vec<Vec<Value>>,
    /// The members of each set and the keys of each map in `state`, in the order they entered it, for
    /// `one of`. Generation state too: the order does not depend on the values, which may be ones the
    /// service chose at random, so a choice means the same member whatever the service returned.
    members: BTreeMap<String, Vec<Value>>,
    /// The number of steps checked so far.
    step: usize,
    /// The action that opened each session, which names the check an event no line takes fails: the same
    /// failure, whichever later action it arrived during, so that shrinking keeps it.
    opened_by: Vec<(Value, String)>,
    /// The `eventually` lines of earlier steps that nothing has met yet, and those for what a dependency
    /// sends, which stay to meet it again (ADR 0052).
    owed: Vec<Owed>,
    /// How many times each obligation of each dependency imitated from a specification has been sent, by
    /// the dependency's index and the obligation's number (ADR 0052).
    sent: BTreeMap<(usize, usize), u32>,
    /// The step that made each obligation, and its action, for reports.
    caused: BTreeMap<(usize, usize), (usize, String)>,
    /// Each imitated dependency's state after the last step, by the dependency's index (ADR 0038).
    infra: Vec<Box<dyn Instance>>,
    /// The rules this test case has applied, each by its action's index and its group (ADR 0056).
    applied: BTreeSet<(usize, usize)>,
    /// What the framework keeps for routing between the dependencies after the last step (ADR 0047).
    routing: infra::Routing,
    /// The step that put each thing a dependency holds, its action, and whether a live service put it,
    /// rather than the specification's own `do` line, for a thing no action takes (ADR 0062).
    put_by: BTreeMap<Value, (usize, String, bool)>,
    /// How many handles each dependency had made after the last step.
    puts_seen: Vec<u64>,
    /// For a search of the model alone (ADR 0078): what `eventually` lines said the service does to an
    /// imitated dependency that it has not done yet.
    deferred: Vec<Deferred>,
}

/// What an `eventually` line said the service does to an imitated dependency, by the dependency's index,
/// with the observation, its resource and its fields.
type Deferred = (usize, String, String, Vec<(String, Val)>);

/// An `eventually` line a step made that nothing has met yet (ADR 0052), with the names it sees as the
/// action saw them, and the state as it was after the action.
#[derive(Debug, Clone)]
struct Owed {
    /// The step that made it, counted from 1, and its action.
    step: usize,
    action: String,
    /// For a line `from` a dependency, whether what the dependency sent has met it (ADR 0052).
    met: bool,
    def: EffectDef,
    each: Vec<(String, Value)>,
    args: Vec<(String, Value)>,
    bindings: Vec<(String, Value)>,
    state: BTreeMap<String, Value>,
    members: BTreeMap<String, Vec<Value>>,
    kinds: Vec<(String, Scalar)>,
}

impl Owed {
    fn env<'a>(&'a self, defs: &'a [RandomDef]) -> Env<'a> {
        Env {
            args: &self.args,
            bindings: &self.bindings,
            state: &self.state,
            defs,
            members: Some(&self.members),
        }
    }

    fn line(&self) -> Line<'_> {
        Line {
            def: &self.def,
            each: self.each.clone(),
        }
    }
}

/// Whether a line is about a session's events, which are read whether or not the services' effects can be
/// observed (ADR 0034).
fn is_event(def: &EffectDef) -> bool {
    matches!(def.kind, EffectDefKind::Event { .. })
}

/// Whether an effect line is about an imitated dependency, which the imitation observes (ADR 0038), or a
/// call to one imitated from its specification (ADR 0031), checked apart.
fn is_dependency(def: &EffectDef) -> bool {
    matches!(
        def.kind,
        EffectDefKind::Dependency { .. } | EffectDefKind::Call { .. }
    )
}

/// Whether an effect line is a call to a dependency imitated from its specification (ADR 0031).
fn is_call(def: &EffectDef) -> bool {
    matches!(def.kind, EffectDefKind::Call { .. })
}

/// A value of the model as an imitation takes it. The checker keeps maps, sets and times out of what is
/// sent.
fn to_val(v: &Value) -> Val {
    match v {
        Value::Bool(b) => Val::Bool(*b),
        Value::Num(n) => Val::Int(*n),
        Value::Text(s) => Val::Text(s.clone()),
        Value::Null => Val::Null,
        Value::Duration(ms) => Val::Duration(*ms),
        Value::Fraction(n) => Val::Decimal(format!("{n}.5")),
        Value::List(items) => Val::List(items.iter().map(to_val).collect()),
        Value::Object(fields) => {
            Val::Object(fields.iter().map(|(k, v)| (k.clone(), to_val(v))).collect())
        }
        Value::Handle(_, n) => Val::Handle(u64::from(*n)),
        other => unreachable!("checked: {other} is not sent to a dependency"),
    }
}

/// A JSON value, such as an output of a setup (ADR 0045), as the model holds it. A number with a fraction
/// is kept as its text.
fn from_json(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(n) => Value::Num(n),
            None => Value::Text(n.to_string()),
        },
        Json::String(s) => Value::Text(s.clone()),
        Json::Array(items) => Value::List(items.iter().map(from_json).collect()),
        Json::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), from_json(v)))
                .collect(),
        ),
    }
}

/// A value an imitation gives, as the model holds it. Its handles are called `handle`.
fn from_val(v: &Val, handle: &str) -> Value {
    match v {
        Val::Null => Value::Null,
        Val::Bool(b) => Value::Bool(*b),
        Val::Int(n) => Value::Num(*n),
        Val::Decimal(d) => match d.strip_suffix(".5").and_then(|n| n.parse::<i64>().ok()) {
            Some(n) if !d.starts_with('-') => Value::Fraction(n),
            _ => Value::Text(d.clone()),
        },
        Val::Text(s) => Value::Text(s.clone()),
        Val::Duration(ms) => Value::Duration(*ms),
        Val::List(items) => Value::List(items.iter().map(|i| from_val(i, handle)).collect()),
        Val::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), from_val(v, handle)))
                .collect(),
        ),
        Val::Handle(n) => Value::Handle(handle.to_string(), *n as u32),
    }
}

/// A refused operation, as a mistake in the specification: one refused for its values is drawn again
/// before it runs, so it is refused here only if the imitation is not deterministic.
fn refusal(r: Refusal) -> EvalError {
    match r {
        Refusal::Mistake(e) | Refusal::Refused(e) => EvalError(e),
    }
}

/// How a report names the platform's choice of a new execution environment (ADR 0043).
pub const NEW_ENVIRONMENT: &str = "new environment";

/// The service of an entry point, `<service>.<port>`.
/// An entry point of an imitation, as the specification's request lines reach it (ADR 0048).
struct EntryPoint {
    addr: std::net::SocketAddr,
}

impl Sut for EntryPoint {
    fn connect(&self) -> std::io::Result<Box<dyn pbt_runner::Stream>> {
        let stream = std::net::TcpStream::connect_timeout(&self.addr, pbt_runner::IO_TIMEOUT)?;
        // A request waits for the function a route invokes, as long as a gateway's longest timeout.
        stream.set_read_timeout(Some(Duration::from_secs(35)))?;
        stream.set_write_timeout(Some(pbt_runner::IO_TIMEOUT))?;
        Ok(Box::new(stream))
    }
}

fn service_of(port: &str) -> &str {
    port.split_once('.').map_or(port, |(s, _)| s)
}

/// Chooses with the test case's choices, and records them, so that the same choices can be made again
/// when the step runs (ADR 0038).
struct Recording<'a> {
    c: &'a mut Choices,
    drawn: Vec<u64>,
    departures: Vec<&'static str>,
}

impl Chooser for Recording<'_> {
    fn choose(&mut self, point: &'static str, max: u64) -> u64 {
        let v = self.c.draw(max);
        self.drawn.push(v);
        if v != 0 && !self.departures.contains(&point) {
            self.departures.push(point);
        }
        v
    }
}

/// Makes the choices recorded when the step was drawn again, and the well-behaved one after them.
struct Replay<'a> {
    choices: &'a [u64],
    at: usize,
}

impl Chooser for Replay<'_> {
    fn choose(&mut self, _point: &'static str, max: u64) -> u64 {
        let v = self.choices.get(self.at).copied().unwrap_or(0).min(max);
        self.at += 1;
        v
    }
}

/// The calls the service made to the dependencies during a step, by the dependency's index, and those a
/// line that names what the call created has taken (ADR 0047).
#[derive(Default, Clone)]
struct StepCalls {
    observed: Vec<(usize, pbt_imitation::Observed)>,
    claimed: Vec<usize>,
    /// For the things delivered together in one step, which are that many actions: what arrived during
    /// the step that the actions before this one took no line for, which is this one's to account for
    /// (ADR 0038, 0053); whether this is one of the later actions, whose lines the step did not time; and
    /// whether more come after it.
    carried: Option<Vec<Observed>>,
    later: bool,
    more_to_come: bool,
}

/// A call the specification expects the service to have made to a dependency (ADR 0038): an effect line,
/// and which of the step's calls it describes.
#[derive(Debug, Clone)]
struct ExpectedCall {
    dependency: String,
    /// Whether the line describes each call of the step, by its place among them; a line that binds
    /// describes only the call it took.
    fits: Vec<bool>,
    shown: String,
}

/// What an effect line about an imitated dependency binds when it describes call `o`, which the imitation
/// of dependency `dependency` reported, with its handles called `handle`, or `None` when it does not
/// (ADR 0038). Its fields are patterns, as every effect line's are (ADR 0040, 0053).
fn observation_matches(
    def: &EffectDef,
    dependency: &str,
    o: &pbt_imitation::Observed,
    handle: &str,
    env: &Env,
    kinds: &[(String, Scalar)],
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    let EffectDefKind::Dependency {
        dependency: d,
        observation,
        resource,
        fields,
        ..
    } = &def.kind
    else {
        unreachable!("a line about a dependency")
    };
    if d != dependency
        || *observation != o.name
        || resource.as_ref().is_some_and(|r| *r != o.resource)
    {
        return Ok(None);
    }
    let mut bound = Vec::new();
    for (n, e) in fields {
        let Some((_, v)) = o.fields.iter().find(|(m, _)| m == n) else {
            return Ok(None);
        };
        if !field_matches(e, &from_val(v, handle), env, kinds, &mut bound)? {
            return Ok(None);
        }
    }
    where_holds(def, bound, env)
}

/// Whether a value an imitation reported matches a field's pattern, collecting what it binds.
fn field_matches(
    e: &Expr,
    actual: &Value,
    env: &Env,
    kinds: &[(String, Scalar)],
    bound: &mut Vec<(String, Value)>,
) -> Result<bool, EvalError> {
    let json = |v: &Value| match v {
        Value::Bool(_)
        | Value::Num(_)
        | Value::Text(_)
        | Value::Null
        | Value::Fraction(_)
        | Value::List(_)
        | Value::Object(_) => Some(v.to_json()),
        _ => None,
    };
    match &e.kind {
        // A whole field takes any value the imitation reports, a handle or a duration as well.
        ExprKind::Any(id, _) => {
            bound.push((id.name.clone(), actual.clone()));
            Ok(true)
        }
        ExprKind::Object { .. } | ExprKind::List { .. } => match json(actual) {
            Some(j) => matches(e, &j, env, kinds, bound),
            None => Ok(false),
        },
        ExprKind::Str(parts) if check::binds_in_text(e) => {
            let Value::Text(text) = actual else {
                return Ok(false);
            };
            Ok(
                match match_text(parts, text, env, &|s| s.to_string(), false, false)? {
                    Some(b) => {
                        bound.extend(b);
                        true
                    }
                    None => false,
                },
            )
        }
        _ => Ok(eval(e, env)? == *actual),
    }
}

/// A call the service made to a dependency, as a report shows it.
fn show_call(dependency: &str, o: &pbt_imitation::Observed, handle: &str) -> String {
    let mut s = format!("{dependency} {} on {}", o.name, o.resource);
    for (i, (n, v)) in o.fields.iter().enumerate() {
        s.push_str(if i == 0 { " with " } else { ", " });
        s.push_str(&format!("{n} {}", from_val(v, handle)));
    }
    s
}

/// The running services, by port as a request names it, `<service>.<port>`, and the sessions held open on
/// them (ADR 0034). Each service has one port for now; several services run together (ADR 0041).
pub struct Ports {
    by_name: BTreeMap<String, Box<dyn Sut>>,
    sessions: Sessions,
    /// The imitated dependencies, when the specification has any (ADR 0038).
    infra: Option<Infra>,
    /// The Lambda functions, by service name, with the pollers of their event sources (ADR 0043).
    functions: BTreeMap<
        String,
        (
            Arc<pbt_lambda::Function>,
            Vec<pbt_lambda::event_source::EventSource>,
        ),
    >,
    /// What the live services send each other, in a run of several specifications (ADR 0063).
    observer: Option<crate::Observer>,
}

impl Ports {
    /// Gives the listeners that carry what the live services send each other (ADR 0063).
    pub fn observe(&mut self, observer: crate::Observer) {
        self.observer = Some(observer);
    }

    /// What each running process has written since this was last asked, by the name of its service or of
    /// the dependency run from its image (ADR 0079). Those that wrote nothing are left out.
    fn output(&mut self) -> BTreeMap<String, Written> {
        let mut written = BTreeMap::new();
        let mut add = |name: &str, output: std::io::Result<pbt_runner::Output>| {
            let (text, lost) = match output {
                Ok(o) => (String::from_utf8_lossy(&o.text).into_owned(), o.lost),
                Err(e) => (format!("(its output could not be read: {e})\n"), 0),
            };
            if text.is_empty() && lost == 0 {
                return;
            }
            let w = written.entry(name.to_string()).or_insert_with(|| Written {
                process: name.to_string(),
                text: String::new(),
                lost: 0,
            });
            w.text.push_str(&text);
            w.lost += lost;
        };
        // A service is reached at `<service>.<port>`; a dependency run from its image, by its name.
        for (port, sut) in &mut self.by_name {
            add(port.split('.').next().unwrap_or(port), sut.output());
        }
        // A function run on the host writes to the framework, not to a VM (ADR 0043).
        for (name, (function, _)) in &self.functions {
            add(name, Ok(function.take_output()));
        }
        written
    }
}

/// What a request did: the response's fields, or why there is no response; how long it took; the effects
/// it had, when they are observed (ADR 0021), or why they could not be; and whether the service ran out of
/// memory (ADR 0030).
#[derive(Debug, Clone)]
pub struct Response {
    pub fields: Result<Vec<(String, Value)>, NoResponse>,
    /// From the first byte of the request sent to the last byte of the response read.
    pub elapsed: Duration,
    pub effects: Option<Result<Vec<Observed>, String>>,
    /// When each effect line with a bound first matched an effect, from the start of the request: one entry
    /// for each line of the rule that applied, then for each of the action's, `None` for a line without a
    /// bound or that nothing matched (ADR 0030).
    pub matched: Vec<Option<Duration>>,
    /// The service the kernel killed for needing more memory than its limit, by name, if one was.
    pub out_of_memory: Option<String>,
    /// A service that thrashed at its memory limit during the step, by name, if one did (ADR 0077).
    pub thrashed: Option<String>,
    /// When the action started, and the events and ends read on the sessions during the step (ADR 0053).
    pub start: Instant,
    pub events: Vec<Event>,
    /// What happened to the imitated dependencies during the step (ADR 0038).
    pub infra: Option<InfraStep>,
    /// What the Lambda platform did during the step that a report should say, such as an invocation stopped
    /// at its timeout (ADR 0043).
    pub platform: Vec<String>,
}

/// What happened to the imitated dependencies during a step (ADR 0038).
#[derive(Debug, Clone)]
pub struct InfraStep {
    /// Each imitation's state once the service was done with the step.
    pub snapshot: Vec<Box<dyn Instance>>,
    /// What the service did to them, by the dependency's index.
    pub observed: Vec<(usize, pbt_imitation::Observed)>,
    /// Requests outside what an imitation implements, by the dependency's index.
    pub unsupported: Vec<(usize, String)>,
    /// Why each TLS handshake that failed did, by the dependency's index (ADR 0049).
    pub handshakes: Vec<(usize, String)>,
    /// Whether the service was done within the time the framework waited, and how long that was.
    pub settled: Result<(), Duration>,
    /// What the `any` slots of an operation bound.
    pub binds: Vec<(String, Value)>,
    /// For a delivery, the result fields of each thing delivered, in order.
    pub results: Vec<Vec<(String, Value)>>,
    /// What the framework keeps for routing between the dependencies, once the step has ended (ADR 0047).
    pub routing: infra::Routing,
    /// What the live services sent each other during the step (ADR 0063).
    pub exchanges: Vec<crate::Exchange>,
}

/// Sets every service's clock (ADR 0020, 0041).
fn set_clocks(suts: &mut BTreeMap<String, Box<dyn Sut>>, unix_ms: i64) -> std::io::Result<()> {
    suts.values_mut().try_for_each(|s| s.set_clock(unix_ms))
}

/// The effects of every service since the previous call, or, with `peek`, without taking them (ADR 0021,
/// 0041). `None` when no service's effects can be observed.
fn all_effects(
    suts: &mut BTreeMap<String, Box<dyn Sut>>,
    peek: bool,
) -> std::io::Result<Option<Vec<pbt_runner::Effect>>> {
    let mut all: Option<Vec<pbt_runner::Effect>> = None;
    for sut in suts.values_mut() {
        let effects = if peek {
            sut.peek_effects()?
        } else {
            sut.effects()?
        };
        if let Some(effects) = effects {
            all.get_or_insert_with(Vec::new).extend(effects);
        }
    }
    Ok(all)
}

/// The service the kernel killed for its memory limit, by name, if one was (ADR 0030).
fn killed(suts: &mut BTreeMap<String, Box<dyn Sut>>) -> Option<String> {
    suts.iter_mut().find_map(|(port, s)| {
        let service = port.split_once('.').map_or(port.as_str(), |(s, _)| s);
        s.out_of_memory()
            .unwrap_or(false)
            .then(|| service.to_string())
    })
}

/// The service that thrashed at its memory limit during the step, by name, if one did (ADR 0077). Asked
/// after `killed`, which ends the step for each service.
fn thrashed(suts: &mut BTreeMap<String, Box<dyn Sut>>) -> Option<String> {
    suts.iter_mut().find_map(|(port, s)| {
        let service = port.split_once('.').map_or(port.as_str(), |(s, _)| s);
        s.thrashed().then(|| service.to_string())
    })
}

/// Waits, until `deadline` at the latest, for the services to be done with each other (ADR 0041).
fn wait_until_quiet(suts: &mut BTreeMap<String, Box<dyn Sut>>, deadline: Instant) {
    let _timer = pbt_runtime::timing::start("wait.services");
    while suts.values_mut().any(|s| s.busy()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Why a request has no response.
#[derive(Debug, Clone)]
pub enum NoResponse {
    /// None came within the time the framework waited: the rule's bound, or `IO_TIMEOUT` (ADR 0030).
    TimedOut(Duration),
    Failed(String),
}

impl Response {
    fn without_request(events: Vec<Event>) -> Response {
        let now = Instant::now();
        Response {
            fields: Ok(Vec::new()),
            elapsed: Duration::ZERO,
            effects: None,
            matched: Vec::new(),
            out_of_memory: None,
            thrashed: None,
            start: now,
            events,
            infra: None,
            platform: Vec::new(),
        }
    }
}

impl Spec {
    /// Parses and checks a specification. Errors come back rendered, ready to print. Files that settings
    /// name are read relative to the current directory.
    pub fn parse(name: &str, src: &str) -> Result<Spec, String> {
        Spec::parse_in(name, src, Path::new("."))
    }

    /// Parses and checks a specification whose settings name files relative to `base` (ADR 0032).
    pub fn parse_in(name: &str, src: &str, base: &Path) -> Result<Spec, String> {
        let file = parser::parse(src).map_err(|d| diag::render(name, src, &[d]))?;
        let program = check::check(&file, base).map_err(|ds| diag::render(name, src, &ds))?;
        let spec = Spec {
            program,
            name: name.to_string(),
            src: src.to_string(),
            reached: Default::default(),
            planning: Default::default(),
            outputs: std::sync::OnceLock::new(),
            tls: Default::default(),
            members: Vec::new(),
        };
        spec.initial_invariants()
            .map_err(|d| diag::render(name, src, &[d]))?;
        Ok(spec)
    }

    /// Loads the specifications at `paths` to run together, each live (ADR 0063): each is checked on its own,
    /// and then all of them as one, each keeping its own names. One path loads that specification alone.
    pub fn load_together(paths: &[std::path::PathBuf]) -> Result<Spec, String> {
        if let [one] = paths {
            return Spec::load(one);
        }
        let merged = crate::together::merge(paths)?;
        let name = merged
            .members
            .iter()
            .map(|m| m.stem.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let spec = Spec {
            program: merged.program,
            name: name.clone(),
            src: String::new(),
            reached: Default::default(),
            planning: Default::default(),
            outputs: std::sync::OnceLock::new(),
            tls: Default::default(),
            members: merged.members,
        };
        spec.initial_invariants()
            .map_err(|d| format!("error: {name}: {}\n", d.message))?;
        Ok(spec)
    }

    /// The checked specification.
    pub(crate) fn program(&self) -> &Program {
        &self.program
    }

    /// The invariants hold before the first action (ADR 0019). The starting state depends only on the
    /// specification, so this is checked when it is loaded.
    fn initial_invariants(&self) -> Result<(), Diagnostic> {
        let env = Env {
            args: &[],
            bindings: &[],
            state: &BTreeMap::new(),
            defs: &self.program.randoms,
            members: None,
        };
        let mut state = BTreeMap::from([(NOW.to_string(), Value::Time(START))]);
        for (name, init) in &self.program.states {
            let v = eval(init, &env).map_err(|e| Diagnostic::new(init.span.clone(), e.0))?;
            state.insert(name.clone(), v);
        }
        let env = Env {
            args: &[],
            bindings: &[],
            state: &state,
            defs: &self.program.randoms,
            members: None,
        };
        for inv in &self.program.invariants {
            for cond in &inv.conditions {
                let holds =
                    truth(cond, &env).map_err(|e| Diagnostic::new(cond.span.clone(), e.0))?;
                if !holds {
                    return Err(Diagnostic::new(
                        cond.span.clone(),
                        format!(
                            "`{}` does not hold at the start of a test case, where {}",
                            inv.name,
                            read(cond, &state)
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Spec, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new("."));
        Spec::parse_in(&path.display().to_string(), &src, base)
    }

    /// Whether the specification uses `now`, and so needs the service's clock (ADR 0020).
    pub fn uses_time(&self) -> bool {
        self.program.uses_time
    }

    /// Whether the specification expects effects, and so needs them observed (ADR 0021).
    pub fn uses_effects(&self) -> bool {
        self.program.uses_effects
    }

    /// The destinations the specification expects the service to connect to (ADR 0021).
    pub fn destinations(&self) -> &[Destination] {
        &self.program.destinations
    }

    /// The services the specification describes, and how to set each up (ADR 0013), in the order they are
    /// declared. Several run together (ADR 0041).
    pub fn services(&self) -> &[ServiceConfig] {
        &self.program.services
    }

    /// The name the specification goes by in reports: its service's, or its services' joined; for several
    /// specifications run together, theirs (ADR 0063).
    pub fn name(&self) -> String {
        if !self.members.is_empty() {
            return self.name.clone();
        }
        self.program
            .services
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The names of the actions, in the order they are declared.
    pub fn actions(&self) -> Vec<&str> {
        self.program
            .actions
            .iter()
            .map(|a| a.name.as_str())
            .collect()
    }

    /// Connects the first service's port to `sut`.
    pub fn ports(&self, sut: Box<dyn Sut>) -> Ports {
        Ports {
            by_name: BTreeMap::from([(self.program.port.clone(), sut)]),
            sessions: Sessions::default(),
            infra: None,
            functions: BTreeMap::new(),
            observer: None,
        }
    }

    /// Connects the first service's port to `sut`, with the imitated dependencies it was started with.
    pub fn ports_with(&self, sut: Box<dyn Sut>, infra: Option<Infra>) -> Ports {
        Ports {
            infra,
            ..self.ports(sut)
        }
    }

    /// Connects each service's port to its running service, by service name, with the imitated
    /// dependencies they were started with (ADR 0041). Every service with an entry point must have one. A
    /// service without one, such as a function invoked only by an event source, may have one too, whose
    /// clock is set and whose effects are observed as every service's are (ADR 0044).
    pub fn ports_of(
        &self,
        mut suts: BTreeMap<String, Box<dyn Sut>>,
        infra: Option<Infra>,
    ) -> Ports {
        let mut by_name: BTreeMap<String, Box<dyn Sut>> = self
            .program
            .services
            .iter()
            .filter_map(|s| match s.entry_point() {
                Some(port) => {
                    let sut = suts
                        .remove(&s.name)
                        .expect("a running service for every service");
                    Some((format!("{}.{port}", s.name), sut))
                }
                None => suts.remove(&s.name).map(|sut| (s.name.clone(), sut)),
            })
            .collect();
        // A dependency run from its image is reached by its name alone (ADR 0045).
        for r in &self.program.runs {
            if let Some(sut) = suts.remove(&r.config.name) {
                by_name.insert(r.config.name.clone(), sut);
            }
        }
        // An entry point of an imitation, at its own listener for the specification (ADR 0048).
        if let Some(infra) = &infra {
            for (i, d) in self.program.dependencies.iter().enumerate() {
                for r in infra::entry_points(d) {
                    let addr = infra.entry_addr(i, &r, pbt_imitation::Client::Specification);
                    by_name.insert(format!("{}.{r}", d.name), Box::new(EntryPoint { addr }));
                }
            }
        }
        Ports {
            by_name,
            sessions: Sessions::default(),
            infra,
            functions: BTreeMap::new(),
            observer: None,
        }
    }

    /// Each port of each dependency imitated from a specification that the run runs live (ADR 0063): the
    /// dependency's index, the port's name as the dependency's user reaches it, and the live service's
    /// port, `<service>.<port>`, where the framework carries what is sent to it.
    pub fn live_ports(&self) -> Vec<(usize, String, String)> {
        self.program
            .dependencies
            .iter()
            .enumerate()
            .flat_map(|(i, d)| {
                d.live
                    .iter()
                    .flatten()
                    .map(move |(entry, port)| (i, entry.clone(), port.clone()))
            })
            .collect()
    }

    /// Adds a Lambda function, with the pollers of its event sources, each by the dependency it reads
    /// (ADR 0043). A step on that dependency is over once the function's pollers wait for messages again.
    pub fn add_function(
        &self,
        ports: &mut Ports,
        service: &str,
        function: Arc<pbt_lambda::Function>,
        pollers: Vec<(String, pbt_lambda::event_source::EventSource)>,
    ) {
        let mut kept = Vec::new();
        for (dependency, poller) in pollers {
            let infra = ports
                .infra
                .as_ref()
                .expect("an event source reads an imitated dependency");
            infra.add_consumer(self.dependency_index(&dependency), poller.waiting_flag());
            kept.push(poller);
        }
        // An imitation may invoke it, as a gateway's route does (ADR 0048).
        if let Some(infra) = &ports.infra {
            infra.add_function(service, Arc::clone(&function));
        }
        ports
            .functions
            .insert(service.to_string(), (function, kept));
    }

    /// Whether `port`, `<dependency>.<resource>`, is an entry point of an imitated dependency (ADR 0048).
    /// Whether an imitation declares the `disconnect` choice (ADR 0048).
    fn has_disconnect_choice(&self) -> bool {
        self.program
            .dependencies
            .iter()
            .any(|d| declares_disconnect(&d.imitation))
    }

    fn is_entry_point(&self, port: &str) -> bool {
        let Some((d, r)) = port.split_once('.') else {
            return false;
        };
        self.program
            .dependencies
            .iter()
            .find(|x| x.name == d)
            .is_some_and(|x| infra::entry_points(x).iter().any(|e| e == r))
    }

    /// Where each entry point of the imitated dependencies listens for the services, by
    /// `<dependency>.<resource>`, without isolation (ADR 0048).
    pub fn entry_addresses(&self, infra: &Infra) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (i, d) in self.program.dependencies.iter().enumerate() {
            for r in infra::entry_points(d) {
                let addr = infra.entry_addr(i, &r, pbt_imitation::Client::Service);
                out.insert(format!("{}.{r}", d.name), addr.to_string());
            }
        }
        out
    }

    /// Starts the imitated dependencies for a test case, before the service, which finds them at the
    /// addresses `dependency_addresses` gives (ADR 0038). `None` when there are none.
    pub fn start_infra(&self) -> std::io::Result<Option<Infra>> {
        if self.program.dependencies.is_empty() {
            return Ok(None);
        }
        let servers = match self.tls()? {
            Some(tls) => tls.servers.clone(),
            None => Vec::new(),
        };
        Infra::start(&self.program.dependencies, self.initial_routing(), &servers).map(Some)
    }

    /// Whether a dependency is at an `https://` address, and is served over TLS (ADR 0049).
    pub fn uses_tls(&self) -> bool {
        self.program.dependencies.iter().any(|d| d.tls)
    }

    /// The certificate of the run's authority, in PEM, for the trust store of every VM, when a dependency
    /// is served over TLS (ADR 0049).
    pub fn trusted_certificate(&self) -> std::io::Result<Option<String>> {
        Ok(self.tls()?.map(|t| t.authority.pem()))
    }

    fn tls(&self) -> std::io::Result<Option<&Tls>> {
        if !self.uses_tls() {
            return Ok(None);
        }
        let made = self.tls.get_or_init(|| {
            let authority = pbt_tls::Authority::new().map_err(|e| e.to_string())?;
            let servers = self
                .program
                .dependencies
                .iter()
                .map(|d| {
                    // An imitation with entry points names hosts under its own, one for each (ADR 0048).
                    let mut names = vec![d.host.clone()];
                    if !infra::entry_points(d).is_empty() {
                        names.push(format!("*.{}", d.host));
                    }
                    d.tls
                        .then(|| authority.server(&names))
                        .transpose()
                        .map_err(|e| format!("a certificate for `{}`: {e}", d.name))
                })
                .collect::<Result<_, _>>()?;
            Ok(Tls { authority, servers })
        });
        made.as_ref()
            .map(Some)
            .map_err(|e| std::io::Error::other(e.clone()))
    }

    /// Where the service reaches each dependency without isolation: where its imitation listens.
    pub fn dependency_addresses(&self, infra: &Infra) -> BTreeMap<String, String> {
        infra::addresses(infra, &self.program.dependencies)
    }

    /// Gives the outputs the run dependencies' setups wrote, by `<dependency>.<output>`, before the first
    /// test case (ADR 0045). They are read where the specification names them. Only the first call counts.
    pub fn set_outputs(&self, outputs: &BTreeMap<String, Json>) {
        let _ = self.outputs.set(
            outputs
                .iter()
                .map(|(k, v)| (k.clone(), from_json(v)))
                .collect(),
        );
    }

    /// The outputs, as a state that only they are in: what a request, built without the model's state,
    /// can read.
    fn outputs_state(&self) -> BTreeMap<String, Value> {
        self.outputs.get().cloned().unwrap_or_default()
    }

    /// The imitated dependencies (ADR 0038).
    pub fn dependencies(&self) -> &[DependencyDef] {
        &self.program.dependencies
    }

    /// The dependencies run from their own images (ADR 0045).
    pub fn runs(&self) -> &[crate::check::RunDef] {
        &self.program.runs
    }

    fn action(&self, call: &Call) -> &ActionDef {
        match call.reaction {
            Some(r) => &self.program.reactions[r],
            None => &self.program.actions[call.index],
        }
    }

    /// The fields an action's `expect` lines name: its protocol's response fields, or an opening's
    /// (ADR 0034).
    fn fields_of(&self, action: &ActionDef) -> &'static [ResponseField] {
        let Some(req) = &action.request else {
            return &[];
        };
        let decl = protocol::adapter(&req.protocol)
            .expect("a known protocol")
            .declaration();
        match &decl.session {
            Some(session) if req.opens => &session.opening_fields,
            _ => &decl.response_fields,
        }
    }

    /// Opens the session a request asks for, on `stream`, waiting until `deadline` for it to come into
    /// effect (ADR 0034).
    fn open(
        &self,
        sessions: &mut Sessions,
        stream: Box<dyn pbt_runner::Stream>,
        req: &RequestDef,
        args: &[(String, Arg)],
        deadline: Instant,
    ) -> Result<Vec<(String, Value)>, NoResponse> {
        let adapter = protocol::adapter(&req.protocol).expect("a known protocol");
        let session = adapter
            .declaration()
            .session
            .as_ref()
            .expect("checked: the request opens a session");
        let settings = self
            .program
            .settings
            .get(&req.protocol)
            .cloned()
            .unwrap_or_default();
        let codec = adapter.open(args, &settings);
        match sessions.open(
            &req.port,
            stream,
            codec,
            &session.handle,
            session.acknowledged,
            deadline,
        ) {
            Opening::Opened(fields) | Opening::Refused(fields) => Ok(fields),
            Opening::Failed(e) => Err(NoResponse::Failed(e)),
        }
    }
}

/// Something the service did outside its responses: an effect (ADR 0021), or an event or an end on a
/// session (ADR 0034).
#[derive(Debug, Clone)]
pub enum Observed {
    Effect(Effect),
    Event(Event),
}

impl Observed {
    /// When it happened, if the framework knows it as it happened.
    fn at(&self) -> Option<Instant> {
        match self {
            Observed::Effect(Effect::Connection { at, .. }) => *at,
            Observed::Effect(_) => None,
            Observed::Event(e) => Some(e.at),
        }
    }
}

fn observed(effects: Vec<Effect>) -> Vec<Observed> {
    effects.into_iter().map(Observed::Effect).collect()
}

/// An effect line, or one of the lines a `for each` line stands for, with the element's name and value
/// (ADR 0034).
#[derive(Clone)]
struct Line<'a> {
    def: &'a EffectDef,
    each: Vec<(String, Value)>,
}

impl Line<'_> {
    /// Evaluates `f` with the element's name bound, as the line sees it.
    fn with<T>(&self, env: &Env, f: impl FnOnce(&Env) -> T) -> T {
        if self.each.is_empty() {
            return f(env);
        }
        let mut bindings = env.bindings.to_vec();
        bindings.extend(self.each.iter().cloned());
        f(&env.with(&bindings))
    }
}

/// The lines `defs` stand for: each line, and for a `for each` line, one for each element that meets its
/// condition, in the order the elements entered the state.
fn expand<'a>(defs: &[&'a EffectDef], env: &Env) -> Result<Vec<Line<'a>>, EvalError> {
    let mut out = Vec::new();
    for def in defs {
        match &def.each {
            None => out.push(Line {
                def,
                each: Vec::new(),
            }),
            Some(each) => {
                for v in range(&each.name, &each.collection, each.filter.as_ref(), env)? {
                    out.push(Line {
                        def,
                        each: vec![(each.name.clone(), v)],
                    });
                }
            }
        }
    }
    Ok(out)
}

/// The lines of a rule and of its action about what the service does, other than its calls to imitated
/// dependencies, which the imitations observe (ADR 0038).
fn effect_defs<'a>(action: &'a ActionDef, rule: &'a check::Rule) -> Vec<&'a EffectDef> {
    rule.effects
        .iter()
        .chain(&action.effects)
        .filter(|d| !is_dependency(d) && !d.eventually)
        .collect()
}

/// The `eventually` lines of a rule and of its action (ADR 0052).
fn eventually_defs<'a>(action: &'a ActionDef, rule: &'a check::Rule) -> Vec<&'a EffectDef> {
    rule.effects
        .iter()
        .chain(&action.effects)
        .filter(|d| d.eventually)
        .collect()
}

/// When each of `lines` must have matched, counted from `start`, and when the step ends: once every bound
/// of its effect lines has passed, including that of a `for each` line that stands for no line, when the
/// bound is the same for every element (ADR 0053). A bound that cannot be evaluated here is left to
/// `check`, which reports it.
fn deadlines(
    defs: &[&EffectDef],
    lines: &[Line],
    env: &Env,
    start: Instant,
) -> (Vec<Option<Instant>>, Option<Instant>) {
    let each: Vec<Option<Instant>> = lines
        .iter()
        .map(|l| {
            let d = l.with(env, |env| positive(l.def.within.as_ref()?, env).ok())?;
            Some(start + d * pbt_runtime::request_times::slack())
        })
        .collect();
    let mut end = each.iter().flatten().max().copied();
    for def in defs {
        if let (Some(e), Some(d)) = (&def.each, &def.within) {
            let mut read = Vec::new();
            names(d, &mut read);
            if !read.contains(&e.name)
                && let Ok(d) = positive(d, env)
            {
                end = end.max(Some(start + d * pbt_runtime::request_times::slack()));
            }
        }
    }
    (each, end)
}

/// What arrived during a step: the services' effects, when they can be observed, the events on the
/// sessions, and when each line with a bound first matched, from the start of the step.
struct Arrived {
    effects: Option<Result<Vec<Observed>, String>>,
    events: Vec<Event>,
    matched: Vec<Option<Duration>>,
}

/// Waits until every bound of the step's effect lines has passed, whether or not they have matched, and
/// takes what arrived during the step (ADR 0053): what arrives in a step was caused by it, or by nothing.
/// While a line with a bound is unmatched, it notes when one first matched: an effect's or an event's own
/// time, or the time of the look that saw a file so.
fn await_step(
    by_name: &mut BTreeMap<String, Box<dyn Sut>>,
    sessions: &mut Sessions,
    (lines, deadlines, end): (&[Line], &[Option<Instant>], Option<Instant>),
    env: &Env,
    kinds: &[(String, Scalar)],
    start: Instant,
) -> Arrived {
    let mut matched = vec![None; lines.len()];
    let mut events = Vec::new();
    let note = |seen: &[Observed], checked: Instant, matched: &mut [Option<Duration>]| {
        for (i, line) in lines.iter().enumerate() {
            if deadlines[i].is_none() || matched[i].is_some() {
                continue;
            }
            for o in seen {
                if effect_matches(line, o, env, kinds).ok().flatten().is_some() {
                    let t = o.at().unwrap_or(checked).saturating_duration_since(start);
                    matched[i] = Some(matched[i].map_or(t, |m: Duration| m.min(t)));
                }
            }
        }
    };
    let effects = (|| {
        if let Some(end) = end {
            let _timer = pbt_runtime::timing::start("wait.effect bounds");
            loop {
                let checked = Instant::now();
                events.extend(sessions.take());
                let pending = |matched: &[Option<Duration>], now: Instant| -> Vec<usize> {
                    (0..lines.len())
                        .filter(|&i| matched[i].is_none() && deadlines[i].is_some_and(|d| now < d))
                        .collect()
                };
                // A runner that cannot look without taking is looked at only for lines that need it.
                let mut seen = if pending(&matched, checked)
                    .into_iter()
                    .any(|i| !is_event(lines[i].def))
                {
                    all_effects(by_name, true)?
                        .map(observed)
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                seen.extend(events.iter().cloned().map(Observed::Event));
                note(&seen, checked, &mut matched);
                let now = Instant::now();
                // While request times are recorded, what matters is when the lines matched, not what else
                // arrives before their bounds.
                let all_matched =
                    (0..lines.len()).all(|i| deadlines[i].is_none() || matched[i].is_some());
                if now >= end || (all_matched && pbt_runtime::request_times::enabled()) {
                    break;
                }
                if !pending(&matched, now).is_empty() {
                    std::thread::sleep(Duration::from_millis(1));
                } else {
                    std::thread::sleep(end - now);
                }
            }
        }
        let checked = Instant::now();
        events.extend(sessions.take());
        let effects = all_effects(by_name, false)?.map(observed);
        let mut seen = effects.clone().unwrap_or_default();
        seen.extend(events.iter().cloned().map(Observed::Event));
        note(&seen, checked, &mut matched);
        Ok::<_, std::io::Error>(effects)
    })()
    .map_err(|e| e.to_string())
    .transpose();
    Arrived {
        effects,
        events,
        matched,
    }
}

/// The names an expression can see: an action's arguments, the values its response pattern bound, then the
/// state.
struct Env<'a> {
    args: &'a [(String, Value)],
    bindings: &'a [(String, Value)],
    state: &'a BTreeMap<String, Value>,
    /// The `random` definitions, for membership (ADR 0028).
    defs: &'a [RandomDef],
    /// The order in which the keys and elements of each state entered it, for `[… for each …]`.
    members: Option<&'a BTreeMap<String, Vec<Value>>>,
}

impl<'a> Env<'a> {
    /// The same names, with `bindings` in place of this environment's.
    fn with<'b>(&self, bindings: &'b [(String, Value)]) -> Env<'b>
    where
        'a: 'b,
    {
        Env {
            args: self.args,
            bindings,
            state: self.state,
            defs: self.defs,
            members: self.members,
        }
    }

    fn lookup(&self, name: &str) -> &Value {
        self.get(name)
            .unwrap_or_else(|| panic!("the checker resolved `{name}`"))
    }

    /// The value of `name`, or `None` when it has none yet: a name a line binds, while the line is shown
    /// although it matched nothing.
    fn get(&self, name: &str) -> Option<&Value> {
        self.args
            .iter()
            .chain(self.bindings)
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
            .or_else(|| self.state.get(name))
    }
}

/// An expression could not be evaluated, although it passed the checker, such as `store[key]` for a key
/// that is not in `store`. It is a mistake in the specification, not in the service.
#[derive(Debug)]
struct EvalError(String);

fn overflow(e: &Expr) -> EvalError {
    EvalError(format!(
        "`{}` is outside the range of integers",
        crate::format::expr(e)
    ))
}

fn integer(e: &Expr, env: &Env) -> Result<i64, EvalError> {
    match eval(e, env)? {
        Value::Num(n) => Ok(n),
        other => unreachable!("checked: integer is {other}"),
    }
}

/// `a + b` or `a - b`, on integers, durations and times (ADR 0020).
fn arithmetic(op: BinOp, a: Value, b: Value, e: &Expr) -> Result<Value, EvalError> {
    let f = |x: i64, y: i64| {
        if op == BinOp::Add {
            x.checked_add(y)
        } else {
            x.checked_sub(y)
        }
        .ok_or_else(|| overflow(e))
    };
    Ok(match (op, a, b) {
        (_, Value::Num(x), Value::Num(y)) => Value::Num(f(x, y)?),
        (_, Value::Duration(x), Value::Duration(y)) => Value::Duration(f(x, y)?),
        (_, Value::Time(x), Value::Duration(y)) => Value::Time(f(x, y)?),
        (BinOp::Add, Value::Duration(x), Value::Time(y)) => Value::Time(f(x, y)?),
        (BinOp::Sub, Value::Time(x), Value::Time(y)) => Value::Duration(f(x, y)?),
        (_, a, b) => unreachable!("checked: {a} {} {b}", op.as_str()),
    })
}

/// The number an integer, a duration or a time is ordered by.
fn magnitude(v: &Value) -> i64 {
    match v {
        Value::Num(n) | Value::Duration(n) | Value::Time(n) => *n,
        other => unreachable!("checked: ordering {other}"),
    }
}

fn eval(e: &Expr, env: &Env) -> Result<Value, EvalError> {
    Ok(match &e.kind {
        ExprKind::Read(dependency, resource) => env
            .state
            .get(&format!("{}.{}", dependency.name, resource.name))
            .cloned()
            .unwrap_or(Value::List(Vec::new())),
        ExprKind::Num(n) => Value::Num(*n),
        ExprKind::Bool(b) => Value::Bool(*b),
        ExprKind::Any(..) | ExprKind::New(_) => {
            unreachable!("checked: `any` and `new` appear only in patterns and in handles' places")
        }
        ExprKind::Null => Value::Null,
        ExprKind::Raw { text, .. } => Value::Text(text.clone()),
        ExprKind::List { items, .. } => Value::List(
            items
                .iter()
                .map(|i| eval(i, env))
                .collect::<Result<_, _>>()?,
        ),
        ExprKind::Object { spread, fields, .. } => {
            let mut object = match spread {
                Some(x) => match eval(x, env)? {
                    Value::Object(o) => o,
                    other => {
                        return Err(EvalError(format!(
                            "`...{}` copies the fields of an object, but it is {other}",
                            crate::format::expr(x)
                        )));
                    }
                },
                None => BTreeMap::new(),
            };
            for f in fields {
                object.insert(f.key.clone(), eval(&f.value, env)?);
            }
            Value::Object(object)
        }
        ExprKind::Each(b) => {
            let mut out = Vec::new();
            for v in elements(b, env)? {
                out.push(each(b, v, env, |env| eval(&b.body, env))?);
            }
            Value::List(out)
        }
        ExprKind::Duration(n, unit) => Value::Duration(
            i64::try_from(*n)
                .ok()
                .and_then(|n| n.checked_mul(unit.millis() as i64))
                .ok_or_else(|| overflow(e))?,
        ),
        ExprKind::Size(..) => unreachable!("checked: sizes appear only in the service block"),
        ExprKind::Json(inner) => Value::Text(eval(inner, env)?.to_json().to_string()),
        ExprKind::HmacSha256(key, text) => {
            let (Value::Text(key), Value::Text(text)) = (eval(key, env)?, eval(text, env)?) else {
                unreachable!("checked: `hmac_sha256` takes text")
            };
            let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_bytes());
            let tag = ring::hmac::sign(&key, text.as_bytes());
            Value::Text(tag.as_ref().iter().map(|b| format!("{b:02x}")).collect())
        }
        ExprKind::Convert(inner, form) => {
            let ms = match (form, eval(inner, env)?) {
                (Form::Seconds, Value::Duration(ms)) | (Form::UnixSeconds, Value::Time(ms)) => ms,
                (_, other) => unreachable!("checked: {other} as {}", form.as_str()),
            };
            if ms % 1000 != 0 {
                return Err(EvalError(format!(
                    "`{}` is {}, which is not a whole number of seconds",
                    crate::format::expr(inner),
                    eval(inner, env)?
                )));
            }
            Value::Num(ms / 1000)
        }
        ExprKind::Name(n) => env.lookup(n).clone(),
        ExprKind::EmptyMap => Value::Map(BTreeMap::new()),
        ExprKind::EmptySet => Value::Set(BTreeSet::new()),
        ExprKind::Neg(inner) => match eval(inner, env)? {
            Value::Num(n) => Value::Num(n.checked_neg().ok_or_else(|| overflow(e))?),
            Value::Duration(n) => Value::Duration(n.checked_neg().ok_or_else(|| overflow(e))?),
            other => unreachable!("checked: -{other}"),
        },
        ExprKind::Str(parts) => Value::Text(interpolate(parts, env, |s| s.to_string())?),
        ExprKind::Count(inner) => match eval(inner, env)? {
            Value::Map(m) => Value::Num(m.len() as i64),
            Value::Set(s) => Value::Num(s.len() as i64),
            Value::List(l) => Value::Num(l.len() as i64),
            other => unreachable!("checked: count of {other}"),
        },
        ExprKind::Index(m, k) => {
            // An entry of a state is read where it is, without a copy of the whole state.
            if let Some(container) = place(m, env) {
                let key = eval(k, env)?;
                if let Some(v) = entry(container, &key) {
                    return Ok(v.clone());
                }
            }
            let (container, key) = (eval(m, env)?, eval(k, env)?);
            let missing =
                |what: String| EvalError(format!("`{}` has no {what}", crate::format::expr(m)));
            match (container, key) {
                (Value::Map(map), key) => map
                    .get(&key)
                    .cloned()
                    .ok_or_else(|| missing(format!("entry for {key}")))?,
                (Value::Object(o), Value::Text(f)) => o
                    .get(&f)
                    .cloned()
                    .ok_or_else(|| missing(format!("field {}", Value::Text(f.clone()))))?,
                (Value::List(items), Value::Num(i)) => usize::try_from(i)
                    .ok()
                    .and_then(|i| items.get(i).cloned())
                    .ok_or_else(|| missing(format!("element {i}")))?,
                (other, _) => {
                    return Err(EvalError(format!(
                        "`{}` is {other}, which has no fields",
                        crate::format::expr(m)
                    )));
                }
            }
        }
        ExprKind::Not(inner) => Value::Bool(!truth(inner, env)?),
        ExprKind::All(b) => {
            let mut holds = true;
            for v in elements(b, env)? {
                if !each(b, v, env, |env| truth(&b.body, env))? {
                    holds = false;
                    break;
                }
            }
            Value::Bool(holds)
        }
        ExprKind::Sum(b) => {
            let mut sum: i64 = 0;
            for v in elements(b, env)? {
                let n = each(b, v, env, |env| integer(&b.body, env))?;
                sum = sum.checked_add(n).ok_or_else(|| overflow(e))?;
            }
            Value::Num(sum)
        }
        ExprKind::Binary(op, l, r) => match op {
            BinOp::Add | BinOp::Sub => arithmetic(*op, eval(l, env)?, eval(r, env)?, e)?,
            BinOp::Mul => {
                let product = |x: i64, y: i64| x.checked_mul(y).ok_or_else(|| overflow(e));
                match (eval(l, env)?, eval(r, env)?) {
                    (Value::Num(x), Value::Num(y)) => Value::Num(product(x, y)?),
                    (Value::Duration(x), Value::Num(y)) | (Value::Num(y), Value::Duration(x)) => {
                        Value::Duration(product(x, y)?)
                    }
                    (a, b) => unreachable!("checked: {a} * {b}"),
                }
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let (a, b) = (magnitude(&eval(l, env)?), magnitude(&eval(r, env)?));
                Value::Bool(match op {
                    BinOp::Lt => a < b,
                    BinOp::Le => a <= b,
                    BinOp::Gt => a > b,
                    _ => a >= b,
                })
            }
            BinOp::And => Value::Bool(truth(l, env)? && truth(r, env)?),
            BinOp::Or => Value::Bool(truth(l, env)? || truth(r, env)?),
            BinOp::Eq => Value::Bool(eval(l, env)? == eval(r, env)?),
            BinOp::Ne => Value::Bool(eval(l, env)? != eval(r, env)?),
            BinOp::In | BinOp::NotIn => {
                let key = eval(l, env)?;
                // Membership in a `random` definition (ADR 0028); names of values never shadow one.
                if let ExprKind::Name(n) = &r.kind
                    && let Some(def) = env.defs.iter().find(|d| d.name == *n)
                {
                    let found = random::member(&def.alts, &key, env.defs);
                    return Ok(Value::Bool(found == (*op == BinOp::In)));
                }
                let contains = |collection: &Value| match collection {
                    Value::Map(map) => map.contains_key(&key),
                    Value::Set(set) => set.contains(&key),
                    Value::List(items) => items.contains(&key),
                    other => unreachable!("checked: `in` {other}"),
                };
                let found = match place(r, env) {
                    Some(collection) => contains(collection),
                    None => contains(&eval(r, env)?),
                };
                Value::Bool(found == (*op == BinOp::In))
            }
        },
    })
}

/// The value an expression that names a place reads, where it is: a name, a dependency's state, or an
/// entry of one. `None` for any other expression, and for an entry that is not there.
fn place<'a>(e: &Expr, env: &'a Env) -> Option<&'a Value> {
    match &e.kind {
        ExprKind::Name(n) => env.get(n),
        ExprKind::Read(dependency, resource) => env
            .state
            .get(&format!("{}.{}", dependency.name, resource.name)),
        ExprKind::Index(m, k) => entry(place(m, env)?, &eval(k, env).ok()?),
        _ => None,
    }
}

/// The entry of `container` for `key`: a map's value, an object's field or a list's element.
fn entry<'a>(container: &'a Value, key: &Value) -> Option<&'a Value> {
    match (container, key) {
        (Value::Map(map), key) => map.get(key),
        (Value::Object(o), Value::Text(f)) => o.get(f),
        (Value::List(items), Value::Num(i)) => usize::try_from(*i).ok().and_then(|i| items.get(i)),
        _ => None,
    }
}

/// What a binder's name ranges over: a map's keys or a set's elements, in the order they entered a state
/// when it is one (ADR 0028), or a list's elements in order; only those that meet its `where` (ADR 0034).
fn elements(b: &Binder, env: &Env) -> Result<Vec<Value>, EvalError> {
    range(&b.name.name, &b.collection, b.filter.as_ref(), env)
}

/// The elements of `collection`, as `elements` gives them, that meet `filter` with `name` standing for each.
fn range(
    name: &str,
    collection: &Expr,
    filter: Option<&Expr>,
    env: &Env,
) -> Result<Vec<Value>, EvalError> {
    let all = if let ExprKind::Name(n) = &collection.kind
        && !env.args.iter().chain(env.bindings).any(|(a, _)| a == n)
        && let Some(order) = env.members.and_then(|m| m.get(n))
    {
        order.clone()
    } else if let Some(c) = place(collection, env) {
        match c {
            Value::Map(m) => m.keys().cloned().collect(),
            Value::Set(s) => s.iter().cloned().collect(),
            Value::List(items) => items.clone(),
            other => unreachable!("checked: `for each` over {other}"),
        }
    } else {
        match eval(collection, env)? {
            Value::Map(m) => m.into_keys().collect(),
            Value::Set(s) => s.into_iter().collect(),
            Value::List(items) => items,
            other => unreachable!("checked: `for each` over {other}"),
        }
    };
    let Some(filter) = filter else {
        return Ok(all);
    };
    let mut kept = Vec::new();
    for v in all {
        let mut bindings = env.bindings.to_vec();
        bindings.push((name.to_string(), v.clone()));
        if truth(filter, &env.with(&bindings))? {
            kept.push(v);
        }
    }
    Ok(kept)
}

/// Evaluates `f` with the binder's name standing for `value`.
fn each<T>(
    b: &Binder,
    value: Value,
    env: &Env,
    f: impl FnOnce(&Env) -> Result<T, EvalError>,
) -> Result<T, EvalError> {
    let mut bindings = env.bindings.to_vec();
    bindings.push((b.name.name.clone(), value));
    f(&env.with(&bindings))
}

/// The names an expression reads, in the order it first reads them.
fn names(e: &Expr, out: &mut Vec<String>) {
    let mut sub = |e: &Expr| names(e, out);
    match &e.kind {
        ExprKind::Name(n) => {
            if !out.contains(n) {
                out.push(n.clone())
            }
        }
        // What a dependency holds, which the model's state names `<dependency>.<name>`.
        ExprKind::Read(dependency, name) => {
            let n = format!("{}.{}", dependency.name, name.name);
            if !out.contains(&n) {
                out.push(n)
            }
        }
        ExprKind::Neg(x)
        | ExprKind::Count(x)
        | ExprKind::Not(x)
        | ExprKind::Convert(x, _)
        | ExprKind::Json(x) => sub(x),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::HmacSha256(a, b) => {
            sub(a);
            sub(b);
        }
        ExprKind::All(b) | ExprKind::Sum(b) | ExprKind::Each(b) => {
            sub(&b.collection);
            sub(&b.body);
            b.filter.iter().for_each(&mut sub);
        }
        ExprKind::List { items, .. } => items.iter().for_each(sub),
        ExprKind::Object { spread, fields, .. } => {
            spread.iter().for_each(|x| sub(x));
            fields.iter().for_each(|f| sub(&f.value));
        }
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Interp(x) = p {
                    sub(x);
                }
            }
        }
        _ => {}
    }
}

/// The states an expression reads, with their values, as a report shows them: `balances is {1: 5}`.
fn read(e: &Expr, state: &BTreeMap<String, Value>) -> String {
    let mut found = Vec::new();
    names(e, &mut found);
    found
        .iter()
        .filter_map(|n| state.get(n).map(|v| format!("{n} is {v}")))
        .collect::<Vec<_>>()
        .join(", ")
}

fn truth(e: &Expr, env: &Env) -> Result<bool, EvalError> {
    match eval(e, env)? {
        Value::Bool(b) => Ok(b),
        other => unreachable!("checked: condition is {other}"),
    }
}

/// A string's text, with each `{…}` value passed through `encode`.
fn interpolate(
    parts: &[StrPart],
    env: &Env,
    encode: impl Fn(&str) -> String,
) -> Result<String, EvalError> {
    let mut out = String::new();
    for part in parts {
        match part {
            StrPart::Lit(s) => out.push_str(s),
            StrPart::Interp(e) => out.push_str(&encode(&eval(e, env)?.to_text())),
        }
    }
    Ok(out)
}

/// Whether an expression is a JSON object or array.
fn is_json(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Object { .. } | ExprKind::List { .. })
}

/// The JSON value a request body describes.
fn json_value(e: &Expr, env: &Env) -> Result<Json, EvalError> {
    Ok(match &e.kind {
        ExprKind::Object {
            spread: None,
            fields,
            ..
        } => Json::Object(
            fields
                .iter()
                .map(|f| Ok((f.key.clone(), json_value(&f.value, env)?)))
                .collect::<Result<_, EvalError>>()?,
        ),
        ExprKind::List { items, .. } => Json::Array(
            items
                .iter()
                .map(|i| json_value(i, env))
                .collect::<Result<_, _>>()?,
        ),
        _ => eval(e, env)?.to_json(),
    })
}

/// A pattern as it is shown in a report: JSON with each value evaluated, and `any` where a value is bound.
fn show_pattern(e: &Expr, env: &Env) -> Result<String, EvalError> {
    Ok(match &e.kind {
        ExprKind::Object {
            spread,
            fields,
            rest,
        } => {
            let mut parts = spread_fields(spread.as_deref(), fields, env)?
                .into_iter()
                .map(|(k, v)| format!("{}: {}", Json::from(k), v.to_json()))
                .collect::<Vec<_>>();
            for f in fields {
                parts.push(format!(
                    "{}: {}",
                    Json::from(f.key.clone()),
                    show_pattern(&f.value, env)?
                ));
            }
            if *rest {
                parts.push("...".into());
            }
            format!("{{{}}}", parts.join(", "))
        }
        ExprKind::List { items, rest } => {
            let mut parts = items
                .iter()
                .map(|i| show_pattern(i, env))
                .collect::<Result<Vec<_>, _>>()?;
            if *rest {
                parts.push("...".into());
            }
            format!("[{}]", parts.join(", "))
        }
        ExprKind::Any(..) => "any".into(),
        ExprKind::New(_) => "new".into(),
        // A name the line binds elsewhere, when the line matched nothing: as written.
        ExprKind::Name(n) if env.get(n).is_none() => n.clone(),
        // Text that binds with `{any …}`: the values it inserts, and the bindings as written.
        ExprKind::Str(parts) if check::binds_in_text(e) => {
            let mut text = String::new();
            for part in parts {
                match part {
                    StrPart::Lit(s) => text.push_str(s),
                    StrPart::Interp(x) => match &x.kind {
                        ExprKind::Any(id, _) => text.push_str(&format!("{{any {}}}", id.name)),
                        ExprKind::Name(n) if env.get(n).is_none() => {
                            text.push_str(&format!("{{{n}}}"))
                        }
                        _ => text.push_str(&eval(x, env)?.to_text()),
                    },
                }
            }
            Json::String(text).to_string()
        }
        _ => json_value(e, env)?.to_string(),
    })
}

/// The fields `...<value>` copies into an object pattern, without those the pattern writes itself.
fn spread_fields(
    spread: Option<&Expr>,
    fields: &[crate::syntax::Field],
    env: &Env,
) -> Result<Vec<(String, Value)>, EvalError> {
    let Some(x) = spread else {
        return Ok(Vec::new());
    };
    match eval(x, env)? {
        Value::Object(o) => Ok(o
            .into_iter()
            .filter(|(k, _)| !fields.iter().any(|f| f.key == *k))
            .collect()),
        other => Err(EvalError(format!(
            "`...{}` copies the fields of an object, but it is {other}",
            crate::format::expr(x)
        ))),
    }
}

/// Whether `actual` matches the pattern `e`, collecting the values `any` binds.
fn matches(
    e: &Expr,
    actual: &Json,
    env: &Env,
    kinds: &[(String, Scalar)],
    bound: &mut Vec<(String, Value)>,
) -> Result<bool, EvalError> {
    Ok(match &e.kind {
        ExprKind::Object {
            spread,
            fields,
            rest,
        } => {
            let Json::Object(object) = actual else {
                return Ok(false);
            };
            let copied = spread_fields(spread.as_deref(), fields, env)?;
            if !rest && object.len() != fields.len() + copied.len() {
                return Ok(false);
            }
            for (k, v) in &copied {
                if object.get(k) != Some(&v.to_json()) {
                    return Ok(false);
                }
            }
            for f in fields {
                match object.get(&f.key) {
                    Some(v) if matches(&f.value, v, env, kinds, bound)? => {}
                    _ => return Ok(false),
                }
            }
            true
        }
        ExprKind::List { items, rest } => {
            let Json::Array(array) = actual else {
                return Ok(false);
            };
            // With `...`, the list starts with these elements (ADR 0033).
            if array.len() != items.len() && !(*rest && array.len() > items.len()) {
                return Ok(false);
            }
            for (item, v) in items.iter().zip(array) {
                if !matches(item, v, env, kinds, bound)? {
                    return Ok(false);
                }
            }
            true
        }
        ExprKind::Null => actual.is_null(),
        ExprKind::Any(id, _) => {
            let kind = kinds
                .iter()
                .find(|(n, _)| *n == id.name)
                .map_or(Scalar::Any, |(_, k)| *k);
            let value = match (kind, actual) {
                (Scalar::Text | Scalar::Any, Json::String(s)) => Value::Text(s.clone()),
                (Scalar::Integer | Scalar::Any, Json::Number(n)) if n.as_i64().is_some() => {
                    Value::Num(n.as_i64().expect("an integer"))
                }
                (Scalar::Bool | Scalar::Any, Json::Bool(b)) => Value::Bool(*b),
                _ => return Ok(false),
            };
            bound.push((id.name.clone(), value));
            true
        }
        _ => match (eval(e, env)?, actual) {
            (Value::Num(n), Json::Number(m)) => m.as_i64() == Some(n),
            (v @ (Value::Text(_) | Value::Bool(_) | Value::Null | Value::Fraction(_)), a)
            | (v @ (Value::List(_) | Value::Object(_)), a) => v.to_json() == *a,
            _ => false,
        },
    })
}

/// An `expect` line's fields as a report shows them.
fn show_fields(fields: &[(String, Expr)], env: &Env) -> Result<String, EvalError> {
    let mut expected = Vec::new();
    for (f, e) in fields {
        let shown = if is_json(e)
            || matches!(
                e.kind,
                ExprKind::Any(..) | ExprKind::New(_) | ExprKind::Null
            ) {
            show_pattern(e, env)?
        } else {
            eval(e, env)?.to_string()
        };
        expected.push(format!("{f} {shown}"));
    }
    Ok(expected.join(", "))
}

/// Whether a response's fields match an `expect` line's: whether they agree, the fields as a report shows
/// them, and the values the patterns bound.
#[allow(clippy::type_complexity)]
fn match_fields(
    expected: &[(String, Expr)],
    kinds: &[(String, Scalar)],
    fields: &[(String, Value)],
    declared: &[ResponseField],
    env: &Env,
) -> Result<(bool, String, Vec<(String, Value)>), EvalError> {
    let mut observed = Vec::new();
    let mut bound = Vec::new();
    let mut agrees = true;
    for (f, e) in expected {
        let actual = fields
            .iter()
            .find(|(n, _)| n == f)
            .map(|(_, v)| v)
            .expect("the protocol returns every field it defines");
        let ty = declared.iter().find(|d| d.name == *f).map(|d| d.ty);
        if ty == Some(FieldType::Handle) {
            // A handle binds only when there is one: a refused opening has none (ADR 0034).
            match (&e.kind, actual) {
                (ExprKind::New(id), Value::Handle(..)) => {
                    bound.push((id.name.clone(), actual.clone()))
                }
                _ => agrees = false,
            }
            observed.push(format!("{f} {actual}"));
            continue;
        }
        if ty == Some(FieldType::Json) {
            // A JSON field is matched as a pattern, whatever it is written as (ADR 0033).
            let Value::Text(text) = actual else {
                unreachable!("a JSON field is read as its text")
            };
            let json: Json = serde_json::from_str(text).unwrap_or(Json::Null);
            agrees &= matches(e, &json, env, kinds, &mut bound)?;
            observed.push(format!("{f} {json}"));
            continue;
        }
        if ty == Some(FieldType::Headers) {
            agrees &= match_headers(e, actual, env, &mut bound)?;
            observed.push(format!("{f} {actual}"));
            continue;
        }
        if let ExprKind::Any(id, _) = &e.kind {
            bound.push((id.name.clone(), actual.clone()));
            observed.push(format!("{f} {actual}"));
        } else if is_json(e) {
            let Value::Text(body) = actual else {
                unreachable!("checked: a JSON pattern is for a body")
            };
            match serde_json::from_str::<Json>(body) {
                Ok(json) => {
                    agrees &= matches(e, &json, env, kinds, &mut bound)?;
                    observed.push(format!("{f} {json}"));
                }
                Err(_) => {
                    agrees = false;
                    observed.push(format!("{f} {actual}"));
                }
            }
        } else if check::binds_in_text(e) {
            let ExprKind::Str(parts) = &e.kind else {
                unreachable!("a text pattern")
            };
            match match_text(
                parts,
                &actual.to_text(),
                env,
                &|s| s.to_string(),
                false,
                false,
            )? {
                Some(b) => bound.extend(b),
                None => agrees = false,
            }
            observed.push(format!("{f} {actual}"));
        } else {
            let want = eval(e, env)?;
            match (&want, actual) {
                // An object or a list is compared with the body as JSON (ADR 0028).
                (Value::List(_) | Value::Object(_), Value::Text(body)) => {
                    match serde_json::from_str::<Json>(body) {
                        Ok(json) => {
                            agrees &= json == want.to_json();
                            observed.push(format!("{f} {json}"));
                        }
                        Err(_) => {
                            agrees = false;
                            observed.push(format!("{f} {actual}"));
                        }
                    }
                }
                _ => {
                    agrees &= want == *actual;
                    observed.push(format!("{f} {actual}"));
                }
            }
        }
    }
    Ok((agrees, observed.join(", "), bound))
}

/// Whether the headers `actual` (an object of lowercase names) are exactly those the pattern lists, or
/// include them when it ends with `...` (ADR 0040), with matching values, collecting what it binds.
fn match_headers(
    e: &Expr,
    actual: &Value,
    env: &Env,
    bound: &mut Vec<(String, Value)>,
) -> Result<bool, EvalError> {
    let (ExprKind::Object { fields, rest, .. }, Value::Object(headers)) = (&e.kind, actual) else {
        unreachable!("checked: a headers pattern is an object")
    };
    let listed = |name: &String| fields.iter().any(|f| f.key.eq_ignore_ascii_case(name));
    if !rest && !headers.keys().all(listed) {
        return Ok(false);
    }
    for f in fields {
        let Some(Value::Text(value)) = headers.get(&f.key.to_ascii_lowercase()) else {
            return Ok(false);
        };
        match &f.value.kind {
            ExprKind::Any(id, _) => bound.push((id.name.clone(), Value::Text(value.clone()))),
            ExprKind::Str(parts) if check::binds_in_text(&f.value) => {
                match match_text(parts, value, env, &|s| s.to_string(), false, false)? {
                    Some(b) => bound.extend(b),
                    None => return Ok(false),
                }
            }
            _ => {
                if eval(&f.value, env)?.to_text() != *value {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Headers as a pattern matches them: an object of the last value of each, by its name in lower case.
fn header_values(headers: &[(String, String)]) -> Value {
    Value::Object(
        headers
            .iter()
            .map(|(n, v)| (n.to_ascii_lowercase(), Value::Text(v.clone())))
            .collect(),
    )
}

/// A string pattern's parts as text to match: literal text, and the names `{any …}` binds.
enum Piece {
    Lit(String),
    Any(String),
}

/// Matches `text` against a string pattern, collecting the values `{any …}` binds, as text. Inserted values
/// pass through `encode`. With `segment`, a binding matches one or more characters other than `/`; without,
/// any characters. With `rest`, the pattern matches anything that continues it.
fn match_text(
    parts: &[StrPart],
    text: &str,
    env: &Env,
    encode: &dyn Fn(&str) -> String,
    segment: bool,
    rest: bool,
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    let mut pieces = Vec::new();
    for part in parts {
        match part {
            StrPart::Lit(s) => pieces.push(Piece::Lit(s.clone())),
            StrPart::Interp(e) => match &e.kind {
                ExprKind::Any(id, _) => pieces.push(Piece::Any(id.name.clone())),
                _ => pieces.push(Piece::Lit(encode(&eval(e, env)?.to_text()))),
            },
        }
    }
    fn go(
        pieces: &[Piece],
        text: &str,
        segment: bool,
        rest: bool,
        out: &mut Vec<(String, Value)>,
    ) -> bool {
        match pieces.split_first() {
            None => text.is_empty() != rest,
            Some((Piece::Lit(l), more)) => {
                text.starts_with(l.as_str()) && go(more, &text[l.len()..], segment, rest, out)
            }
            Some((Piece::Any(name), more)) => {
                for (i, c) in text.char_indices() {
                    if segment && c == '/' {
                        break;
                    }
                    let end = i + c.len_utf8();
                    out.push((name.clone(), Value::Text(text[..end].to_string())));
                    if go(more, &text[end..], segment, rest, out) {
                        return true;
                    }
                    out.pop();
                }
                false
            }
        }
    }
    let mut out = Vec::new();
    Ok(go(&pieces, text, segment, rest, &mut out).then_some(out))
}

/// Whether `text` matches a file's contents or a request's body pattern: JSON, text with `{any …}`, or a
/// value, collecting what the pattern binds.
fn value_matches(
    e: &Expr,
    bytes: &[u8],
    env: &Env,
    kinds: &[(String, Scalar)],
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(None);
    };
    if is_json(e) {
        let Ok(json) = serde_json::from_str::<Json>(text) else {
            return Ok(None);
        };
        let mut bound = Vec::new();
        return Ok(matches(e, &json, env, kinds, &mut bound)?.then_some(bound));
    }
    if let ExprKind::Str(parts) = &e.kind
        && check::binds_in_text(e)
    {
        return match_text(parts, text, env, &|s| s.to_string(), false, false);
    }
    Ok((eval(e, env)?.to_text() == text).then(Vec::new))
}

/// What a line for a call to a dependency imitated from a specification binds when it matches call `o`,
/// which the imitation of dependency `dependency` reported, or `None` when it does not (ADR 0031). A name
/// bound earlier on the line may be used later on it.
fn call_matches(
    line: &Line,
    dependency: &str,
    o: &pbt_imitation::Observed,
    env: &Env,
    kinds: &[(String, Scalar)],
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    let EffectDefKind::Call {
        dependency: d,
        entry,
        method,
        path,
        headers,
        body,
        answered,
    } = &line.def.kind
    else {
        return Ok(None);
    };
    if d != dependency
        || o.name != "call"
        || o.resource != *entry
        || o.fields.iter().any(|(n, _)| n == "outside")
    {
        return Ok(None);
    }
    let field = |name: &str| {
        o.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| from_val(v, "call"))
            .unwrap_or(Value::Null)
    };
    let text = |name: &str| field(name).to_text();
    if text("method") != *method {
        return Ok(None);
    }
    line.with(env, |env| {
        let mut bound: Vec<(String, Value)> = Vec::new();
        let with = |bound: &[(String, Value)]| {
            let mut b = env.bindings.to_vec();
            b.extend(bound.iter().cloned());
            b
        };
        let Some(b) = match_path(path, &text("path"), env, &http::encode_path_segment)? else {
            return Ok(None);
        };
        bound.extend(b);
        if let Some(h) = headers {
            let names = with(&bound);
            if !match_headers(h, &field("headers"), &env.with(&names), &mut bound)? {
                return Ok(None);
            }
        }
        if let Some(e) = body {
            let names = with(&bound);
            match value_matches(e, text("body").as_bytes(), &env.with(&names), kinds)? {
                Some(b) => bound.extend(b),
                None => return Ok(None),
            }
        }
        if !answered.is_empty() {
            let names = with(&bound);
            let got = [
                ("status".to_string(), field("status")),
                ("headers".to_string(), field("answer_headers")),
                ("body".to_string(), Value::Text(text("answer_body"))),
            ];
            let declared = &protocol::adapter("http")
                .expect("http is built in")
                .declaration()
                .response_fields;
            let (agrees, _, b) = match_fields(answered, kinds, &got, declared, &env.with(&names))?;
            if !agrees {
                return Ok(None);
            }
            bound.extend(b);
        }
        where_holds(line.def, bound, env)
    })
}

/// A call to a dependency imitated from a specification, as a report shows it (ADR 0031).
fn show_spec_call(dependency: &str, o: &pbt_imitation::Observed) -> String {
    let field = |name: &str| {
        o.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| from_val(v, "call"))
            .unwrap_or(Value::Null)
    };
    let mut s = format!(
        "http {} {} to {dependency}",
        field("method").to_text(),
        Json::String(field("path").to_text())
    );
    let body = field("body").to_text();
    if !body.is_empty() {
        s.push_str(&format!(" with body {body}"));
    }
    match field("status") {
        Value::Null => s.push_str(", unanswered"),
        status => s.push_str(&format!(", answered {status}")),
    }
    s
}

/// What an effect line binds when it matches what was observed, or `None` when it does not (ADR 0021,
/// 0034).
fn effect_matches(
    line: &Line,
    observed: &Observed,
    env: &Env,
    kinds: &[(String, Scalar)],
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    line.with(env, |env| line_matches(line.def, observed, env, kinds))
}

fn line_matches(
    line: &EffectDef,
    observed: &Observed,
    env: &Env,
    kinds: &[(String, Scalar)],
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    if let (
        EffectDefKind::Event {
            handle,
            end,
            fields,
        },
        Observed::Event(event),
    ) = (&line.kind, observed)
    {
        if *end != event.end || eval(handle, env)? != event.handle {
            return Ok(None);
        }
        let mut bound = Vec::new();
        for (name, pattern) in fields {
            let Some((_, Value::Text(text))) = event.fields.iter().find(|(n, _)| n == name) else {
                return Ok(None);
            };
            let json: Json = serde_json::from_str(text).unwrap_or(Json::Null);
            if !matches(pattern, &json, env, kinds, &mut bound)? {
                return Ok(None);
            }
        }
        return where_holds(line, bound, env);
    }
    let Observed::Effect(effect) = observed else {
        return Ok(None);
    };
    let mut bound = Vec::new();
    let mut part = |m: Option<Vec<(String, Value)>>| match m {
        Some(b) => {
            bound.extend(b);
            true
        }
        None => false,
    };
    let matched = match (&line.kind, effect) {
        (
            EffectDefKind::File {
                change,
                path,
                contents,
            },
            Effect::File {
                path: p,
                change: c,
                contents: actual,
            },
        ) => {
            change == c
                && part(match_path(path, p, env, &|s| s.to_string())?)
                && match (contents, actual) {
                    (None, _) => true,
                    (Some(e), Some(bytes)) => part(value_matches(e, bytes, env, kinds)?),
                    (Some(_), None) => false,
                }
        }
        (
            EffectDefKind::Http {
                method,
                path,
                destination,
                headers,
                body,
                ..
            },
            Effect::Connection {
                destination: d,
                received:
                    Received::Http {
                        method: m,
                        path: p,
                        headers: h,
                        body: b,
                    },
                ..
            },
        ) => {
            destination == d
                && method == m
                && part(match_path(path, p, env, &http::encode_path_segment)?)
                && match headers {
                    None => true,
                    Some(e) => {
                        let mut got = Vec::new();
                        let ok = match_headers(e, &header_values(h), env, &mut got)?;
                        ok && part(Some(got))
                    }
                }
                && match body {
                    None => true,
                    Some(e) => part(value_matches(e, b, env, kinds)?),
                }
        }
        (
            EffectDefKind::Connection {
                destination,
                contents,
            },
            Effect::Connection {
                destination: d,
                received,
                ..
            },
        ) => {
            destination == d
                && match (contents, received) {
                    (None, _) => true,
                    (Some(e), Received::Bytes(bytes)) => part(value_matches(e, bytes, env, kinds)?),
                    (Some(_), _) => false,
                }
        }
        _ => false,
    };
    if !matched {
        return Ok(None);
    }
    where_holds(line, bound, env)
}

/// `bound`, if the line's `where` holds with it.
fn where_holds(
    line: &EffectDef,
    bound: Vec<(String, Value)>,
    env: &Env,
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    if let Some(w) = &line.where_ {
        let mut bindings = env.bindings.to_vec();
        bindings.extend(bound.iter().cloned());
        if !truth(w, &env.with(&bindings))? {
            return Ok(None);
        }
    }
    Ok(Some(bound))
}

fn match_path(
    path: &PathPattern,
    actual: &str,
    env: &Env,
    encode: &dyn Fn(&str) -> String,
) -> Result<Option<Vec<(String, Value)>>, EvalError> {
    match_text(&path.parts, actual, env, encode, true, path.rest)
}

/// What `match_effects` finds: what the lines bound and which owed lines were met, or what to report.
type Paired = Result<(Vec<(String, Value)>, Vec<bool>), Unpaired>;

/// Effect lines and effects that could not be paired, from the pairing that matches the most lines.
struct Unpaired {
    /// The lines nothing matched, by index.
    lines: Vec<usize>,
    /// Whether some effect is accounted for by no line, and the first such.
    unaccounted: bool,
    first_unaccounted: Option<Observed>,
    /// The effects no line accounts for, by index.
    unaccounted_at: Vec<usize>,
    /// Both as a report shows them.
    expected: String,
    observed: String,
}

/// Pairs the effect lines with the observed effects, each line with one effect it matches (ADR 0021), and
/// as many of the `owed` lines as can be after them: `owed[k][j]` says whether line `k` that earlier steps
/// still owe matches effect `j` (ADR 0052). On success, what the lines bound and which owed lines were
/// met; otherwise what to report.
#[allow(clippy::type_complexity)]
fn match_effects(
    lines: &[Line],
    effects: &[Observed],
    env: &Env,
    kinds: &[(String, Scalar)],
    owed: &[Vec<bool>],
) -> Result<Result<(Vec<(String, Value)>, Vec<bool>), Unpaired>, EvalError> {
    let mut candidates = Vec::new();
    for line in lines {
        let mut row = Vec::new();
        for effect in effects {
            row.push(effect_matches(line, effect, env, kinds)?);
        }
        candidates.push(row);
    }
    for row in owed {
        candidates.push(row.iter().map(|&m| m.then(Vec::new)).collect());
    }
    let required = lines.len();
    // The pairing that matches the most lines, then the most owed lines, by search: specifications expect
    // few effects per request.
    fn search(
        candidates: &[Vec<Option<Vec<(String, Value)>>>],
        required: usize,
        line: usize,
        used: &mut Vec<bool>,
        current: &mut Vec<Option<usize>>,
        best: &mut Vec<Option<usize>>,
    ) {
        let count = |p: &[Option<usize>]| {
            let r = p.iter().take(required).flatten().count();
            (r, p.iter().flatten().count() - r)
        };
        if line == candidates.len() {
            if count(current) > count(best) || best.len() < current.len() {
                *best = current.clone();
            }
            return;
        }
        if best.len() == candidates.len() && count(best) == (required, candidates.len() - required)
        {
            return;
        }
        for (j, c) in candidates[line].iter().enumerate() {
            if c.is_some() && !used[j] {
                used[j] = true;
                current.push(Some(j));
                search(candidates, required, line + 1, used, current, best);
                current.pop();
                used[j] = false;
            }
        }
        current.push(None);
        search(candidates, required, line + 1, used, current, best);
        current.pop();
    }
    let mut best = Vec::new();
    search(
        &candidates,
        required,
        0,
        &mut vec![false; effects.len()],
        &mut Vec::new(),
        &mut best,
    );
    let met: Vec<bool> = best[required..].iter().map(Option::is_some).collect();
    let used: Vec<usize> = best.iter().flatten().copied().collect();
    let unmatched_lines: Vec<usize> = (0..lines.len()).filter(|&i| best[i].is_none()).collect();
    let unmatched: Vec<&Line> = unmatched_lines.iter().map(|&i| &lines[i]).collect();
    let unaccounted: Vec<&Observed> = effects
        .iter()
        .enumerate()
        .filter(|(j, _)| !used.contains(j))
        .map(|(_, e)| e)
        .collect();
    if unmatched.is_empty() && unaccounted.is_empty() {
        let mut bound = Vec::new();
        for (row, j) in candidates.iter_mut().zip(&best).take(required) {
            bound.extend(row[j.expect("every line matched")].take().expect("a match"));
        }
        return Ok(Ok((bound, met)));
    }
    let expected = if unmatched.is_empty() {
        "no other effects".to_string()
    } else {
        unmatched
            .iter()
            .map(|l| show_line(l, env))
            .collect::<Result<Vec<_>, _>>()?
            .join("; ")
    };
    let observed = if unaccounted.is_empty() {
        "no such effect".to_string()
    } else {
        unaccounted
            .iter()
            .map(|e| show_effect(e))
            .collect::<Vec<_>>()
            .join("; ")
    };
    Ok(Err(Unpaired {
        lines: unmatched_lines,
        unaccounted: !unaccounted.is_empty(),
        first_unaccounted: unaccounted.first().map(|e| (*e).clone()),
        unaccounted_at: (0..effects.len()).filter(|j| !used.contains(j)).collect(),
        expected,
        observed,
    }))
}

/// An effect line as a report shows it: its values evaluated, and `{any name}` where a value is bound.
fn show_line(line: &Line, env: &Env) -> Result<String, EvalError> {
    line.with(env, |env| show_def(line.def, env))
}

fn show_def(line: &EffectDef, env: &Env) -> Result<String, EvalError> {
    let text = |parts: &[StrPart], encode: &dyn Fn(&str) -> String| -> Result<String, EvalError> {
        let mut s = String::new();
        for part in parts {
            match part {
                StrPart::Lit(l) => s.push_str(l),
                StrPart::Interp(e) => match &e.kind {
                    ExprKind::Any(id, _) => s.push_str(&format!("{{any {}}}", id.name)),
                    ExprKind::Name(n) if env.get(n).is_none() => s.push_str(&format!("{{{n}}}")),
                    _ => s.push_str(&encode(&eval(e, env)?.to_text())),
                },
            }
        }
        Ok(s)
    };
    let path = |p: &PathPattern, encode: &dyn Fn(&str) -> String| -> Result<String, EvalError> {
        let mut s = text(&p.parts, encode)?;
        if p.rest {
            s.push_str("...");
        }
        Ok(Json::String(s).to_string())
    };
    let value = |e: &Expr| -> Result<String, EvalError> {
        if is_json(e) {
            show_pattern(e, env)
        } else if let ExprKind::Str(parts) = &e.kind
            && check::binds_in_text(e)
        {
            Ok(Json::String(text(parts, &|s| s.to_string())?).to_string())
        } else if let ExprKind::Name(n) = &e.kind
            && env.get(n).is_none()
        {
            Ok(n.clone())
        } else {
            Ok(Json::String(eval(e, env)?.to_text()).to_string())
        }
    };
    Ok(match &line.kind {
        EffectDefKind::File {
            change,
            path: p,
            contents,
        } => {
            let mut s = format!(
                "file {} at {}",
                change.as_str(),
                path(p, &|s| s.to_string())?
            );
            if let Some(c) = contents {
                s.push_str(&format!(", contents {}", value(c)?));
            }
            s
        }
        EffectDefKind::Http {
            method,
            path: p,
            destination,
            from,
            headers,
            body,
        } => {
            let mut s = match from {
                None => format!(
                    "http {method} {} on {}",
                    path(p, &http::encode_path_segment)?,
                    Json::String(destination.clone())
                ),
                Some(f) => format!(
                    "http {method} {} to {destination} from {f}",
                    path(p, &http::encode_path_segment)?,
                ),
            };
            if let Some(h) = headers {
                s.push_str(&format!(" with headers {}", show_pattern(h, env)?));
            }
            if let Some(b) = body {
                let with = if headers.is_some() { "," } else { " with" };
                s.push_str(&format!("{with} body {}", value(b)?));
            }
            s
        }
        EffectDefKind::Connection {
            destination,
            contents,
        } => {
            let mut s = format!("connection on {}", Json::String(destination.clone()));
            if let Some(c) = contents {
                s.push_str(&format!(", contents {}", value(c)?));
            }
            s
        }
        EffectDefKind::Dependency {
            dependency,
            observation,
            resource,
            fields,
            binds,
        } => {
            let mut s = format!("{dependency} {observation}");
            for (_, name) in binds {
                s.push_str(&format!(" new {name}"));
            }
            if let Some(r) = resource {
                s.push_str(&format!(" on {r}"));
            }
            for (i, (n, e)) in fields.iter().enumerate() {
                s.push_str(if i == 0 { " with " } else { ", " });
                let shown = if is_pattern(e) {
                    show_pattern(e, env)?
                } else {
                    eval(e, env)?.to_string()
                };
                s.push_str(&format!("{n} {shown}"));
            }
            s
        }
        EffectDefKind::Event {
            handle,
            end,
            fields,
        } => {
            let word = if *end { "end" } else { "event" };
            let mut s = format!("{word} on {}", eval(handle, env)?);
            for (name, pattern) in fields {
                s.push_str(&format!(", {name} {}", show_pattern(pattern, env)?));
            }
            s
        }
        EffectDefKind::Call {
            dependency,
            entry,
            method,
            path: p,
            headers,
            body,
            answered,
        } => {
            let mut s = format!(
                "http {method} {} to {dependency}.{entry}",
                path(p, &http::encode_path_segment)?
            );
            let mut sep = " with ";
            if let Some(h) = headers {
                s.push_str(&format!("{sep}headers {}", show_pattern(h, env)?));
                sep = ", ";
            }
            if let Some(b) = body {
                s.push_str(&format!("{sep}body {}", value(b)?));
            }
            for (i, (n, e)) in answered.iter().enumerate() {
                s.push_str(if i == 0 { " answered with " } else { ", " });
                s.push_str(&format!("{n} {}", show_pattern(e, env)?));
            }
            s
        }
        EffectDefKind::Send { method, url, .. } => {
            format!("http {method} {}", Json::String(eval(url, env)?.to_text()))
        }
    })
}

/// Whether a field of an effect line about a dependency is a pattern rather than the value it must have.
fn is_pattern(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Any(..) | ExprKind::Object { .. } | ExprKind::List { .. }
    ) || check::binds_in_text(e)
}

/// Whether an effect line about a dependency binds anything with `any` or `new`, and so takes one call
/// when its rule is checked (ADR 0047).
fn binds_any(def: &EffectDef) -> bool {
    fn any_in(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Any(..) => true,
            ExprKind::Object { fields, .. } => fields.iter().any(|f| any_in(&f.value)),
            ExprKind::List { items, .. } => items.iter().any(any_in),
            ExprKind::Str(_) => check::binds_in_text(e),
            _ => false,
        }
    }
    let EffectDefKind::Dependency { fields, binds, .. } = &def.kind else {
        return false;
    };
    !binds.is_empty() || fields.iter().any(|(_, e)| any_in(e))
}

/// What was observed, as a report shows it.
fn show_effect(observed: &Observed) -> String {
    let effect = match observed {
        Observed::Effect(e) => e,
        Observed::Event(event) => {
            let word = if event.end { "end" } else { "event" };
            let mut s = format!("{word} on {}", event.handle);
            for (name, v) in &event.fields {
                let shown = match v {
                    Value::Text(t) => t.clone(),
                    other => other.to_string(),
                };
                // `errors []` is what a line leaves out, so it is not shown.
                if !(name == "errors" && shown == "[]") {
                    s.push_str(&format!(", {name} {shown}"));
                }
            }
            return s;
        }
    };
    let bytes = |b: &[u8]| match std::str::from_utf8(b) {
        Ok(text) => match serde_json::from_str::<Json>(text) {
            Ok(json) if text.trim_start().starts_with(['{', '[']) => json.to_string(),
            _ => Json::String(text.to_string()).to_string(),
        },
        Err(_) => format!("{} bytes that are not text", b.len()),
    };
    match effect {
        Effect::File {
            path,
            change,
            contents,
        } => {
            let mut s = format!("file {} at {}", change.as_str(), Json::String(path.clone()));
            match (change, contents) {
                (FileChange::Deleted, _) => {}
                (_, Some(c)) => s.push_str(&format!(", contents {}", bytes(c))),
                (_, None) => s.push_str(", contents that could not be read"),
            }
            s
        }
        Effect::Connection {
            destination,
            received,
            ..
        } => {
            let to = Json::String(destination.clone());
            match received {
                Received::Refused => format!("connection on {to}, refused"),
                Received::Http {
                    method, path, body, ..
                } => {
                    let mut s = format!("http {method} {} on {to}", Json::String(path.clone()));
                    if !body.is_empty() {
                        s.push_str(&format!(" with body {}", bytes(body)));
                    }
                    s
                }
                Received::Bytes(b) => format!("connection on {to}, contents {}", bytes(b)),
            }
        }
    }
}

/// A mistake in the specification that only shows while it runs, such as `store[key]` for a key that is
/// not in `store`. It stops the run as a panic with this payload, so that a caller can report it as a
/// problem with the specification rather than with the service.
#[derive(Debug, Clone)]
pub struct SpecMistake(pub String);

fn spec_error(action: &str, e: EvalError) -> ! {
    std::panic::panic_any(SpecMistake(format!("in `{action}`: {}", e.0)))
}

/// How many test cases applied each rule (ADR 0056): of the specification's actions, by the action's index
/// and the rule's group, and of each dependency imitated from its specification, by the dependency's index
/// too.
#[derive(Debug, Default)]
struct Reached {
    cases: u64,
    /// Whether the last test case counted applied a rule no earlier one did (ADR 0057).
    new: bool,
    own: BTreeMap<(usize, usize), u64>,
    dependencies: BTreeMap<(usize, usize, usize), u64>,
}

impl Spec {
    /// Counts the rules a test case applied, once each, when it has run its last step.
    fn count_reached(&self, model: &Model) {
        let mut reached = self.reached.lock().unwrap_or_else(|e| e.into_inner());
        reached.cases += 1;
        let mut new = false;
        for key in &model.applied {
            let n = reached.own.entry(*key).or_default();
            new |= *n == 0;
            *n += 1;
        }
        for (d, instance) in model.infra.iter().enumerate() {
            if let Some(imitation) = spec_imitation(&**instance) {
                for &(a, g) in &imitation.applied {
                    let n = reached.dependencies.entry((d, a, g)).or_default();
                    new |= *n == 0;
                    *n += 1;
                }
            }
        }
        reached.new = new;
    }

    /// How many of the run's test cases applied each rule of each action, of the specification and of
    /// each dependency imitated from its specification, as `pbt run` shows it after a run that passes
    /// (ADR 0056). Empty when no test case finished.
    pub fn reached(&self) -> String {
        let reached = self.reached.lock().unwrap_or_else(|e| e.into_inner());
        if reached.cases == 0 {
            return String::new();
        }
        let planning = self.planning.lock().unwrap_or_else(|e| e.into_inner());
        let width = reached.cases.to_string().len().max(3);
        let mut out = format!(
            "How many of the {} test cases applied each rule:\n",
            reached.cases
        );
        // What the search of the model found, and how its paths did when replayed (ADR 0058).
        if let Some(took) = planning.searched {
            let rules: usize = self.program.actions.iter().map(groups_len).sum();
            let unfollowed: Vec<String> = planning
                .unfollowed
                .iter()
                .map(|&i| format!("`{}`", self.program.actions[i].name))
                .collect();
            let unfollowed = match unfollowed.as_slice() {
                [] => String::new(),
                names => format!("; it could not follow {}", names.join(", ")),
            };
            out.push_str(&format!(
                "(a search of the model found a path to {} of the specification's {rules} rules in {:.1}s{unfollowed})\n",
                planning.found.len(),
                took.as_secs_f64()
            ));
        }
        let mut section = |title: String,
                           file: &str,
                           src: &str,
                           action: &ActionDef,
                           count: &dyn Fn(usize) -> u64,
                           note: &dyn Fn(usize) -> &'static str| {
            let line = src[..action.span.start.min(src.len())]
                .matches('\n')
                .count()
                + 1;
            out.push_str(&format!("\n{title}  ({file}:{line})\n"));
            // A rule's alternative outcomes share its group, and count as the rule (ADR 0031).
            let mut groups: Vec<&check::Rule> = Vec::new();
            for r in &action.rules {
                if groups.last().is_none_or(|last| last.group != r.group) {
                    groups.push(r);
                }
            }
            for r in groups {
                let shown = match (&r.when, groups_len(action)) {
                    (None, 1) => "(no rules)".to_string(),
                    (None, _) => "otherwise".to_string(),
                    // As written: names given with `let` are expanded before the checker
                    // sees the rule (ADR 0054), but its statement keeps the span of its text.
                    (Some(cond), _) => shorten(
                        &r.written
                            .as_ref()
                            .and_then(|span| written_condition(src, span.start))
                            .unwrap_or_else(|| format!("when {}", crate::format::expr(cond))),
                    ),
                };
                out.push_str(&format!(
                    "{:>width$}  {shown}{}\n",
                    count(r.group),
                    note(r.group)
                ));
            }
        };
        for (i, action) in self.program.actions.iter().enumerate() {
            // Run together, each action is shown in its own specification's lines (ADR 0063).
            let (file, src) = self
                .members
                .iter()
                .find(|m| action.name.starts_with(&format!("{}: ", m.stem)))
                .map_or((self.name.as_str(), self.src.as_str()), |m| {
                    (m.file.as_str(), m.src.as_str())
                });
            let note = |g: usize| match &planning.searched {
                Some(_) if !planning.found.contains(&(i, g)) => "  (no path in the model)",
                Some(_) if planning.missed.contains(&(i, g)) => "  (its path did not apply it)",
                _ => "",
            };
            section(
                action.name.clone(),
                file,
                src,
                action,
                &|g| reached.own.get(&(i, g)).copied().unwrap_or(0),
                &note,
            );
        }
        for (d, dependency) in self.program.dependencies.iter().enumerate() {
            // A dependency that runs live is counted in its own specification's actions (ADR 0063).
            let Some(def) = dependency
                .spec
                .as_ref()
                .filter(|_| dependency.live.is_none())
            else {
                continue;
            };
            for (i, action) in def.program.actions.iter().enumerate() {
                section(
                    format!("{}: {}", dependency.name, action.name),
                    &def.file,
                    &def.src,
                    action,
                    &|g| reached.dependencies.get(&(d, i, g)).copied().unwrap_or(0),
                    &|_| "",
                );
            }
        }
        out
    }
}

/// How many rules an action has, counting a rule's alternative outcomes as one.
fn groups_len(action: &ActionDef) -> usize {
    let mut groups: Vec<usize> = action.rules.iter().map(|r| r.group).collect();
    groups.dedup();
    groups.len()
}

/// The text of a `when` rule from `when` up to its `->`, which no condition holds outside a string.
fn written_condition(src: &str, start: usize) -> Option<String> {
    let text = src.get(start..)?;
    if !text.starts_with("when") {
        return None;
    }
    let (mut in_string, mut escaped) = (false, false);
    for (i, ch) in text.char_indices() {
        match ch {
            _ if escaped => escaped = false,
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '-' if !in_string && text[i..].starts_with("->") => {
                return Some(text[..i].trim_end().to_string());
            }
            _ => {}
        }
    }
    None
}

/// A rule's condition, shortened to fit a line of a report.
fn shorten(text: &str) -> String {
    const MOST: usize = 90;
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= MOST {
        flat
    } else {
        let kept: String = flat.chars().take(MOST - 1).collect();
        format!("{kept}…")
    }
}

impl Spec {
    /// A step that missed a time bound while a service thrashed at its memory limit is the service's need
    /// for more memory than its limit, not its speed (ADR 0077).
    fn thrashing_explains(&self, v: Violation, response: &Response) -> Violation {
        let Some(name) = response
            .thrashed
            .as_ref()
            .filter(|_| v.kind == Kind::Timeout)
        else {
            return v;
        };
        let service = self.program.services.iter().find(|s| &s.name == name);
        let limit = service
            .and_then(|s| s.memory_limit)
            .map_or_else(String::new, |b| format!(" of {}", size(b)));
        let whose = match service {
            Some(s) if self.program.services.len() > 1 => format!("`{}`", s.name),
            _ => "the service".to_string(),
        };
        Violation {
            kind: Kind::Resource,
            check: v.check.clone(),
            expected: format!("{whose} works within its `memory_limit`{limit}"),
            observed: format!(
                "it thrashed at its `memory_limit`{limit} during `{}`, reading its own evicted files again, so that {}",
                v.check, v.expected
            ),
        }
    }
}

impl StateMachine for Spec {
    type Model = Model;
    type Command = Call;
    type Sut = Ports;
    type Response = Response;

    fn init_model(&self) -> Model {
        let env = Env {
            args: &[],
            bindings: &[],
            state: &BTreeMap::new(),
            defs: &self.program.randoms,
            members: None,
        };
        let state: BTreeMap<String, Value> = self
            .program
            .states
            .iter()
            .map(|(name, init)| {
                let v = eval(init, &env).unwrap_or_else(|e| spec_error(name, e));
                (name.clone(), v)
            })
            .chain([(NOW.to_string(), Value::Time(START))])
            .collect();
        let mut state = state;
        state.extend(self.outputs_state());
        let infra: Vec<Box<dyn Instance>> = self
            .program
            .dependencies
            .iter()
            .map(|d| infra::create(d).unwrap_or_else(|e| spec_error(&d.name, EvalError(e))))
            .collect();
        self.read_infra(&infra, &mut state);
        let mut members = BTreeMap::new();
        for (name, v) in &state {
            enter(&mut members, name, v);
        }
        Model {
            step: 0,
            opened_by: Vec::new(),
            owed: Vec::new(),
            sent: BTreeMap::new(),
            caused: BTreeMap::new(),
            infra,
            applied: BTreeSet::new(),
            routing: self.initial_routing(),
            put_by: BTreeMap::new(),
            puts_seen: vec![0; self.program.dependencies.len()],
            deferred: Vec::new(),
            state,
            drawn: vec![Vec::new(); self.program.randoms.len()],
            members,
        }
    }

    fn gen_command(&self, model: &Model, c: &mut Choices) -> Option<Call> {
        let sources = random::Sources {
            earlier: &model.drawn,
            members: &model.members,
            defs: &self.program.randoms,
        };
        let randoms = &self.program.randoms;
        // An action is chosen only when every argument can be drawn (ADR 0015). A choice is an action's
        // index, so that what it means does not depend on the state; drawn at random, it is one of the
        // ready actions, and replayed, one that is not ready gives way to the next that is (ADR 0057).
        let actions = &self.program.actions;
        let Value::Time(now) = model.state[NOW] else {
            unreachable!("checked: `now` is a time")
        };
        // What a dependency imitated from a specification owes is sent at a step boundary the test case
        // chooses, and may be sent again (ADR 0052). Which is a choice among everything owed, in the order
        // owed, so that it means the same whether or not something was sent before; what is never sent in a
        // step is sent at settling.
        let owed = self.owed_by_dependencies(model);
        if !owed.is_empty() && c.draw(1) == 1 {
            let (d, o, _) = owed[c.draw(owed.len() as u64 - 1) as usize];
            return Some(self.owed_call(model, d, o, now));
        }
        // What the dependencies hold for others reaches it first (ADR 0047).
        let (routed, routing, routing_choices) = self.routed(model, c, now);
        // What reached a consumer of a dependency imitated from its specification is taken at a step
        // boundary the test case chooses; which queue's is a choice among those with something waiting
        // (ADR 0061).
        let waiting = self.imitated_waiting(&routed);
        if !waiting.is_empty() && c.draw(1) == 1 {
            let (d, r) = &waiting[c.draw(waiting.len() as u64 - 1) as usize];
            let mut call = self.imitated_delivery(model, &routed, &routing, *d, r, c, now);
            call.routing = routing_choices;
            return Some(call);
        }
        let ready = |i: usize| {
            // What a dependency delivers is its pick, when its contract allows a delivery (ADR 0038).
            if let Some(op) = &actions[i].operation
                && op.delivers.is_some()
            {
                if let Some(function) = self.function_target(op) {
                    return routing.queues[function].ready(now);
                }
                return routed[self.dependency_index(&op.dependency)]
                    .ready(&op.operation, &op.resource);
            }
            actions[i]
                .params
                .iter()
                .all(|(_, r)| random::ready(&randoms[*r].alts, &sources))
        };
        let ready_now: Vec<u64> = (0..actions.len())
            .filter(|&i| ready(i))
            .map(|i| i as u64)
            .collect();
        // A path found in the model chooses the action and its arguments (ADR 0058), or a case being
        // rebuilt its next command, and ends once its last has run.
        if !self.steer_step(model, &routed, &routing, &ready, c, now) {
            return None;
        }
        let first = c.draw_among(actions.len() as u64 - 1, &ready_now) as usize;
        let index = (0..actions.len())
            .map(|i| (first + i) % actions.len())
            .find(|&i| ready(i))?;
        let action = &self.program.actions[index];
        if action
            .operation
            .as_ref()
            .is_some_and(|op| op.delivers.is_some())
        {
            let mut call = self.delivery(model, &routed, &routing, index, c, now);
            call.routing = routing_choices;
            return Some(call);
        }
        let draw_args = |c: &mut Choices| -> Vec<(String, Value)> {
            action
                .params
                .iter()
                .map(|(name, random)| {
                    let alts = &randoms[*random].alts;
                    let value = c.span(|c| random::draw(alts, &sources, c));
                    (name.clone(), value)
                })
                .collect()
        };
        let mut args = draw_args(c);
        let mut chosen = (Vec::new(), Vec::new());
        // What a dependency refuses from anyone, such as an empty message, no other service could send, so
        // other values are drawn (ADR 0038).
        if let Some(op) = &action.operation {
            let mut attempts = 0;
            loop {
                let refused = match self.try_operation(&routed, op, &args, now, c) {
                    Ok(made) => {
                        chosen = made;
                        break;
                    }
                    Err(refused) => refused,
                };
                attempts += 1;
                if attempts == REFUSED_ATTEMPTS {
                    spec_error(
                        &action.name,
                        EvalError(format!(
                            "`{}` refused every value drawn for it: {refused}",
                            op.dependency
                        )),
                    );
                }
                args = draw_args(c);
            }
        }
        // A request to a function URL may find the function in a new execution environment, as Lambda may
        // give it one before any invocation (ADR 0043).
        let new_environment =
            action.request.as_ref().is_some_and(|r| {
                self.is_function(service_of(&r.port)) || self.is_entry_point(&r.port)
            }) && c.draw(1) == 1;
        let contents = self.contents_of(&routed, &routing, args.iter().map(|(_, v)| v));
        let routing = routing_choices;
        // A client that goes away may cause no `$disconnect` (ADR 0048).
        let mut departures = chosen.1;
        let disconnect = if action.disconnects && self.has_disconnect_choice() {
            c.draw(1)
        } else {
            0
        };
        if disconnect == 1 {
            departures.push(pbt_imitation::DISCONNECT_DEPARTURE);
        }
        Some(Call {
            action: action.name.clone(),
            args,
            index,
            now,
            delivery: None,
            new_environment,
            routing,
            chosen: chosen.0,
            departures,
            disconnect,
            owed: None,
            reaction: None,
            delivered: None,
            untaken: false,
            imitated: None,
            contents,
        })
    }

    fn run(&self, ports: &mut Ports, model: &Model, call: &Call, c: &mut Choices) -> Response {
        let _timer = pbt_runtime::timing::start_named(|| format!("step: {}", call.action));
        self.step_runs(c);
        // The dependencies imitated from a specification draw from the test case's choices while the step
        // runs (ADR 0031).
        let lent: Vec<_> = self
            .program
            .dependencies
            .iter()
            .filter_map(|d| d.spec.as_ref().map(|s| std::sync::Arc::clone(&s.live)))
            .collect();
        let Some(live) = lent.first() else {
            let response = self.run_drawn(ports, model, call);
            self.step_ran(c);
            return response;
        };
        // Every such dependency shares the one sequence, in the order they draw.
        *live.lock().expect("choices") = Some(std::mem::replace(c, Choices::replay(&[])));
        let mut response = self.run_drawn(ports, model, call);
        if let Some(back) = live.lock().expect("choices").take() {
            *c = back;
        }
        self.step_ran(c);
        // What the live services sent each other during the step (ADR 0063).
        if let Some(observer) = &ports.observer {
            observer.settle(Instant::now() + IO_TIMEOUT);
            let exchanges = observer.take();
            if let Some(step) = &mut response.infra {
                step.exchanges = exchanges;
            }
        }
        response
    }

    fn check(&self, model: &mut Model, call: &Call, response: &Response) -> Result<(), Violation> {
        // What the Lambda platform did during the step explains what was observed (ADR 0043).
        self.check_step(model, call, response)
            .map_err(|v| self.thrashing_explains(v, response))
            .map_err(|mut v| {
                if !response.platform.is_empty() {
                    v.observed = format!("{} ({})", v.observed, response.platform.join("; "));
                }
                v
            })
    }

    /// Settles the system once the last step has run (ADR 0052): waits until the service is done, and
    /// reports an `eventually` line that nothing has met, at the step that made it. What else arrives then
    /// is not checked.
    fn reached_new(&self) -> bool {
        let mut reached = self.reached.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut reached.new)
    }

    fn prepare(&self, seed: u64) {
        self.plan(seed);
    }

    /// In the order the specification declares the services, then the dependencies run from their images.
    fn output(&self, sut: &mut Ports) -> Vec<Written> {
        let mut written = sut.output();
        let declared = self.program.services.iter().map(|s| &s.name);
        let runs = self.program.runs.iter().map(|r| &r.config.name);
        let mut ordered: Vec<Written> = declared
            .chain(runs)
            .filter_map(|name| written.remove(name))
            .collect();
        ordered.extend(written.into_values());
        ordered
    }

    fn begin(&self, c: &mut Choices) {
        self.begin_plan(c);
    }

    fn rebuild(&self, steps: Vec<pbt_runtime::stateful::Rebuilt<Call>>) -> bool {
        self.rebuild_from(steps);
        true
    }

    fn finish(&self, ports: &mut Ports, model: &mut Model) -> Result<(), Violation> {
        self.count_reached(model);
        self.plan_finished(model);
        // What the dependencies owe is sent first, and the service deals with it (ADR 0052).
        self.send_owed(ports, model)?;
        // A line for what a dependency never sent: the specifications disagree.
        if let Some(o) = model
            .owed
            .iter()
            .find(|o| !o.met && matches!(&o.def.kind, EffectDefKind::Http { from: Some(_), .. }))
        {
            let shown = show_line(&o.line(), &o.env(&self.program.randoms)).unwrap_or_default();
            return Err(Violation {
                kind: Kind::Specification,
                check: o.action.clone(),
                expected: String::new(),
                observed: format!(
                    "{shown} eventually, owed since step {}, is something the dependency's specification never sent; the two specifications must agree",
                    o.step
                ),
            });
        }
        model
            .owed
            .retain(|o| !matches!(&o.def.kind, EffectDefKind::Http { from: Some(_), .. }));
        if model.owed.is_empty() {
            return Ok(());
        }
        let Ports {
            by_name,
            sessions,
            infra,
            ..
        } = ports;
        wait_until_quiet(by_name, Instant::now() + IO_TIMEOUT);
        if let Some(infra) = infra {
            infra.settle(Instant::now() + IO_TIMEOUT);
        }
        let effects = all_effects(by_name, false).ok().flatten();
        let observes = effects.is_some();
        let mut seen = effects.map(observed).unwrap_or_default();
        seen.extend(sessions.take().into_iter().map(Observed::Event));
        let defs = &self.program.randoms;
        let mut fits = Vec::new();
        for o in &model.owed {
            let env = o.env(defs);
            let line = o.line();
            let mut row = Vec::new();
            for e in &seen {
                let m = effect_matches(&line, e, &env, &o.kinds)
                    .map_err(|e| Violation {
                        kind: Kind::Specification,
                        check: o.action.clone(),
                        expected: String::new(),
                        observed: e.0,
                    })?
                    .is_some();
                row.push(m);
            }
            fits.push(row);
        }
        let (_, met) = pairing(&fits, seen.len());
        // A line about effects that cannot be observed cannot be met, and is not checked.
        let unmet = model
            .owed
            .iter()
            .zip(&met)
            .filter(|(o, m)| m.is_none() && (observes || is_event(&o.def)))
            .map(|(o, _)| o)
            .min_by_key(|o| o.step);
        let Some(o) = unmet else {
            return Ok(());
        };
        let shown = show_line(&o.line(), &o.env(defs)).map_err(|e| Violation {
            kind: Kind::Specification,
            check: o.action.clone(),
            expected: String::new(),
            observed: e.0,
        })?;
        Err(Violation {
            kind: Kind::Timeout,
            check: o.action.clone(),
            expected: format!("{shown} eventually, owed since step {}", o.step),
            observed: "none had come once the test case had settled".to_string(),
        })
    }
}

impl Spec {
    /// Runs a step, with what it drew already drawn.
    fn run_drawn(&self, ports: &mut Ports, model: &Model, call: &Call) -> Response {
        if call.owed.is_some() {
            return self.run_owed(ports, model, call);
        }
        if call.imitated.is_some() {
            return self.run_imitated(ports, call);
        }
        if call.new_environment
            && let Some(service) = self
                .action(call)
                .request
                .as_ref()
                .map(|r| service_of(&r.port))
            && let Some((function, _)) = ports.functions.get(service)
        {
            function.new_environment();
        }
        // Behind an entry point, the function a route invokes starts in a new environment (ADR 0048).
        if call.new_environment
            && self
                .action(call)
                .request
                .as_ref()
                .is_some_and(|r| self.is_entry_point(&r.port))
            && let Some(infra) = &ports.infra
        {
            infra.new_environment_next();
        }
        let mut response = self.run_step(ports, model, call);
        // An invocation stopped at its timeout is told on the step's line (ADR 0043).
        for (name, (function, _)) in &ports.functions {
            for timeout in function.take_timeouts() {
                response.platform.push(format!(
                    "`{name}` was stopped at its timeout of {}",
                    value::duration(timeout.as_millis() as i64)
                ));
            }
        }
        response
    }
}

/// A request's values, as its adapter receives them: the head's words and values, then its fields.
fn request_args(req: &RequestDef, env: &Env) -> Result<Vec<(String, Arg)>, EvalError> {
    let mut args = Vec::new();
    for (name, v) in &req.head {
        let arg = match v {
            HeadValue::Word(w) => Arg::Word(w.clone()),
            HeadValue::Value(e, FieldType::Path) => {
                let ExprKind::Str(parts) = &e.kind else {
                    unreachable!("checked: a path is a string")
                };
                Arg::Text(interpolate(parts, env, http::encode_path_segment)?)
            }
            HeadValue::Value(e, _) => Arg::Text(eval(e, env)?.to_text()),
        };
        args.push((name.clone(), arg));
    }
    for (name, ty, e) in &req.fields {
        let arg = match ty {
            FieldType::Headers => {
                let ExprKind::Object { fields, .. } = &e.kind else {
                    unreachable!("checked: headers are an object")
                };
                Arg::Headers(
                    fields
                        .iter()
                        .map(|f| Ok((f.key.clone(), eval(&f.value, env)?.to_text())))
                        .collect::<Result<_, EvalError>>()?,
                )
            }
            _ if req.json.contains(name) => Arg::Json(json_value(e, env)?),
            _ => Arg::Text(eval(e, env)?.to_text()),
        };
        args.push((name.clone(), arg));
    }
    Ok(args)
}

/// Sends a request through its protocol's adapters and reads the response (ADR 0026): the framework owns
/// the stream, and every read and write fails once `deadline` has passed (ADR 0030). A layered adapter's
/// request is encoded by the adapter beneath it, and the response decoded back up.
fn exchange(
    stream: &mut dyn pbt_runner::Stream,
    protocol: &str,
    args: &[(String, Arg)],
    settings: &BTreeMap<String, protocol::Settings>,
    deadline: Instant,
) -> Result<Vec<(String, Value)>, String> {
    use std::io::{Read, Write};
    let _timer = pbt_runtime::timing::start("request");
    let mut chain: Vec<&dyn Adapter> = Vec::new();
    let mut adapter = protocol::adapter(protocol).expect("a known protocol");
    let mut args = args.to_vec();
    let bytes = loop {
        chain.push(adapter);
        let name = &adapter.declaration().name;
        let s = settings.get(name).cloned().unwrap_or_default();
        match adapter.encode(&args, &s) {
            Encoded::Bytes(b) => break b,
            Encoded::Lower(lower) => {
                let beneath = adapter
                    .declaration()
                    .beneath
                    .as_deref()
                    .expect("an adapter that encodes to fields has one beneath it");
                adapter = protocol::adapter(beneath).expect("a known protocol");
                args = lower;
            }
        }
    };
    let mut stream = Deadline { stream, deadline };
    stream.write_all(&bytes).map_err(|e| e.to_string())?;
    let bottom = *chain.last().expect("one adapter");
    let mut raw = Vec::new();
    let mut buf = [0; 8192];
    loop {
        if let Some(end) = bottom.complete(&raw)
            && raw.len() >= end
        {
            raw.truncate(end);
            break;
        }
        match stream.read(&mut buf).map_err(|e| e.to_string())? {
            0 => break,
            n => raw.extend_from_slice(&buf[..n]),
        }
    }
    let mut fields = bottom.decode(protocol::Received::Bytes(&raw))?;
    for upper in chain.iter().rev().skip(1) {
        fields = upper.decode(protocol::Received::Lower(fields))?;
    }
    Ok(fields)
}

/// A stream whose reads and writes wait no later than `deadline`.
struct Deadline<'a> {
    stream: &'a mut dyn pbt_runner::Stream,
    deadline: Instant,
}

impl Deadline<'_> {
    /// Limits the next read or write to the time left.
    fn limit(&mut self) -> std::io::Result<()> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the time for the response has passed",
            ));
        }
        self.stream.set_timeout(Some(left))
    }
}

impl std::io::Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.limit()?;
        self.stream.read(buf)
    }
}

impl std::io::Write for Deadline<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.limit()?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// The rule of `action` that applies: the first whose `when` holds, or the last.
fn rule<'a>(action: &'a ActionDef, env: &Env) -> Result<&'a check::Rule, EvalError> {
    for r in &action.rules {
        match &r.when {
            Some(cond) if !truth(cond, env)? => continue,
            _ => return Ok(r),
        }
    }
    unreachable!("checked: the rules end with `otherwise`")
}

/// The duration of a bound. One that is not positive is a mistake in the specification.
fn positive(e: &Expr, env: &Env) -> Result<Duration, EvalError> {
    match eval(e, env)? {
        Value::Duration(ms) if ms > 0 => Ok(Duration::from_millis(ms as u64)),
        Value::Duration(ms) => Err(EvalError(format!(
            "`within {}` is {}, but a bound must be longer than nothing",
            crate::format::expr(e),
            value::duration(ms)
        ))),
        other => unreachable!("checked: `within` {other}"),
    }
}

/// The CPU time the service behind `port` has used, while request times are recorded.
fn cpu_usage(
    suts: &mut BTreeMap<String, Box<dyn Sut>>,
    port: &str,
) -> Option<pbt_runner::CpuUsage> {
    if !pbt_runtime::request_times::enabled() {
        return None;
    }
    suts.get_mut(port)?.cpu_usage().ok().flatten()
}

/// What `PBT_REQUEST_TIMES` records of one request.
struct RequestTime<'a> {
    action: &'a ActionDef,
    call: &'a Call,
    port: &'a str,
    /// The rule that applied, by its place in the action, if it was known before the request.
    rule: Option<usize>,
    /// Its bound, if it was known before the request.
    bound: Option<Duration>,
    fields: &'a Result<Vec<(String, Value)>, NoResponse>,
    elapsed: Duration,
    /// Readings before the request, once the response was read, and once the step's effect lines had
    /// been waited for.
    cpu: [Option<pbt_runner::CpuUsage>; 3],
    /// When each effect line's bound ran out, stretched by `PBT_REQUEST_TIMES_SLACK`, and when one first
    /// matched it.
    effect_bounds: &'a [Option<Instant>],
    matched: &'a [Option<Duration>],
    start: Instant,
}

/// Appends one line about a request to `PBT_REQUEST_TIMES`.
fn record_request_time(t: RequestTime) {
    let us = |d: Duration| d.as_micros() as u64;
    let diff = |a: Option<pbt_runner::CpuUsage>, b: Option<pbt_runner::CpuUsage>| -> Json {
        let (Some(a), Some(b)) = (a, b) else {
            return Json::Null;
        };
        serde_json::json!({
            "usage_us": b.usage.saturating_sub(a.usage),
            "user_us": b.user.saturating_sub(a.user),
            "system_us": b.system.saturating_sub(a.system),
            "waited_us": a.waited.zip(b.waited).map(|(a, b)| b.saturating_sub(a)),
            "machine_busy_us": b.machine_busy.saturating_sub(a.machine_busy),
            "machine_idle_us": b.machine_idle.saturating_sub(a.machine_idle),
            "machine_steal_us": b.machine_steal.saturating_sub(a.machine_steal),
        })
    };
    let args: serde_json::Map<String, Json> = t
        .call
        .args
        .iter()
        .map(|(name, v)| {
            let v = match v {
                Value::Num(n) => Json::from(*n),
                Value::Text(s) => serde_json::json!({ "len": s.chars().count() }),
                other => Json::from(other.to_string().chars().take(80).collect::<String>()),
            };
            (name.clone(), v)
        })
        .collect();
    let (outcome, status) = match t.fields {
        Ok(f) => (
            "response",
            f.iter()
                .find(|(n, _)| n == "status")
                .map(|(_, v)| Json::from(v.to_string())),
        ),
        Err(NoResponse::TimedOut(_)) => ("timed out", None),
        Err(NoResponse::Failed(_)) => ("failed", None),
    };
    let slack = pbt_runtime::request_times::slack();
    let effects: Vec<Json> = t
        .effect_bounds
        .iter()
        .enumerate()
        .map(|(i, deadline)| {
            serde_json::json!({
                "bound_us": deadline.map(|d| us(d.saturating_duration_since(t.start) / slack)),
                "matched_us": t.matched.get(i).copied().flatten().map(us),
            })
        })
        .collect();
    let line = serde_json::json!({
        "label": pbt_runtime::request_times::label(),
        "port": t.port,
        "action": t.action.name,
        "rule": t.rule,
        "args": args,
        "outcome": outcome,
        "status": status,
        "bound_us": t.bound.map(us),
        "elapsed_us": us(t.elapsed),
        "cpu_response": diff(t.cpu[0], t.cpu[1]),
        "cpu_step": diff(t.cpu[0], t.cpu[2]),
        "effects": effects,
    });
    pbt_runtime::request_times::write(&line.to_string());
}

/// A time a request or an effect took, to a tenth of a millisecond.
fn elapsed(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms >= 1000.0 {
        format!("{:.2}s", ms / 1000.0)
    } else {
        format!("{ms:.1}ms")
    }
}

/// An amount of memory as a specification writes it, in the largest unit that divides it.
fn size(bytes: u64) -> String {
    use crate::syntax::SizeUnit;
    for unit in [SizeUnit::GiB, SizeUnit::MiB, SizeUnit::KiB] {
        if bytes.is_multiple_of(unit.bytes()) {
            return format!("{}{}", bytes / unit.bytes(), unit.as_str());
        }
    }
    format!("{bytes}B")
}

/// Checks an invariant in the state after `action` (ADR 0019).
fn check_invariant(
    inv: &InvariantDef,
    action: &str,
    model: &Model,
    defs: &[RandomDef],
) -> Result<(), Violation> {
    let state = &model.state;
    let env = Env {
        args: &[],
        bindings: &[],
        state,
        defs,
        members: Some(&model.members),
    };
    for cond in &inv.conditions {
        let holds = truth(cond, &env).map_err(|e| Violation {
            kind: Kind::Specification,
            check: inv.name.clone(),
            expected: String::new(),
            observed: e.0,
        })?;
        if !holds {
            return Err(Violation {
                kind: Kind::Invariant,
                check: inv.name.clone(),
                expected: crate::format::expr(cond),
                observed: format!("after `{action}`, {}", read(cond, state)),
            });
        }
    }
    Ok(())
}

impl Spec {
    /// The changes a rule's postconditions and the action's make, evaluated in the state before the action.
    fn changes(
        &self,
        model: &Model,
        action: &ActionDef,
        rule: &check::Rule,
        env: &Env,
    ) -> Result<Vec<Change>, EvalError> {
        let mut changes: Vec<Change> = Vec::new();
        for update in rule.updates.iter().chain(&action.updates) {
            change(&model.state, update, env, &mut changes)?;
        }
        Ok(changes)
    }
}

/// The change one postcondition makes, evaluated in the state before the action, added to `changes`; for
/// a line with `for each`, one for each element (ADR 0038).
fn change(
    state: &BTreeMap<String, Value>,
    update: &Update,
    env: &Env,
    changes: &mut Vec<Change>,
) -> Result<(), EvalError> {
    let value = |e: &Expr| eval(e, env);
    let change = match update {
        Update::Each(each, inner) => {
            for v in range(&each.name, &each.collection, each.filter.as_ref(), env)? {
                let mut bindings = env.bindings.to_vec();
                bindings.push((each.name.clone(), v));
                change(state, inner, &env.with(&bindings), changes)?;
            }
            return Ok(());
        }
        Update::Set(x, e) if x == NOW => match value(e)? {
            Value::Time(ms) if ms % 1000 != 0 => {
                return Err(EvalError(format!(
                    "`now` is a whole number of seconds, but would become {}",
                    value::time(ms)
                )));
            }
            v => Change::Set(x.clone(), v),
        },
        Update::Set(x, e) => Change::Set(x.clone(), value(e)?),
        Update::Put(x, k, e) => Change::Entry(x.clone(), value(k)?, Some(value(e)?)),
        Update::PutField(x, k, path, e) => {
            let key = value(k)?;
            let entry = match &state[x] {
                Value::Map(m) => m.get(&key).cloned(),
                _ => None,
            };
            let Some(mut entry) = entry else {
                return Err(EvalError(format!("`{x}` has no entry for {key}")));
            };
            let mut at = &mut entry;
            for f in path {
                let Value::Object(o) = at else {
                    return Err(EvalError(format!(
                        "`{x}[{key}]` has no field \"{f}\" to set: it is not an object"
                    )));
                };
                at = o.entry(f.clone()).or_insert(Value::Null);
            }
            *at = value(e)?;
            // Earlier lines about other fields of the same entry are kept.
            if let Some(Change::Entry(_, _, Some(prev))) = changes
                .iter_mut()
                .find(|c| matches!(c, Change::Entry(y, l, Some(_)) if y == x && *l == key))
            {
                let mut at = prev;
                for f in &path[..path.len() - 1] {
                    let Value::Object(o) = at else { break };
                    at = o.entry(f.clone()).or_insert(Value::Null);
                }
                if let Value::Object(o) = at {
                    o.insert(path[path.len() - 1].clone(), value(e)?);
                }
                return Ok(());
            }
            Change::Entry(x.clone(), key, Some(entry))
        }
        Update::Remove(x, k) => match &state[x] {
            Value::Set(_) => Change::Member(x.clone(), value(k)?, false),
            _ => Change::Entry(x.clone(), value(k)?, None),
        },
        Update::Insert(x, k) => Change::Member(x.clone(), value(k)?, true),
    };
    if let Some(clash) = changes.iter().find_map(|c| c.contradicts(&change)) {
        return Err(EvalError(clash));
    }
    changes.push(change);
    Ok(())
}

impl Spec {
    /// Checks one action's response and effects, and advances the model past it. The calls it expects of
    /// dependencies are added to `calls`, to be checked once the whole step has been (ADR 0038).
    fn check_one(
        &self,
        model: &mut Model,
        call: &Call,
        response: &Response,
        calls: &mut Vec<ExpectedCall>,
        step_calls: &mut StepCalls,
    ) -> Result<(), Violation> {
        let action = self.action(call);
        model.step += 1;
        if let Ok(fields) = &response.fields {
            for (_, v) in fields {
                if matches!(v, Value::Handle(..)) {
                    model.opened_by.push((v.clone(), action.name.clone()));
                }
            }
        }
        for ((_, value), (_, random)) in call.args.iter().zip(&action.params) {
            if !model.drawn[*random].contains(value) {
                model.drawn[*random].push(value.clone());
            }
        }
        let mistake = |e: EvalError| Violation {
            kind: Kind::Specification,
            check: action.name.clone(),
            expected: String::new(),
            observed: e.0,
        };
        let violation = |kind: Kind, expected: String, observed: String| Violation {
            kind,
            check: action.name.clone(),
            expected,
            observed,
        };

        // The calls to dependencies imitated from a specification outside the rules were answered before
        // the service responded, so the rules may test what they bound (ADR 0031). They are taken whether or
        // not they bind anything.
        let extended;
        let call = if !action.effects.iter().any(is_call) {
            call
        } else {
            let env = Env {
                args: &call.args,
                bindings: &[],
                state: &model.state,
                defs: &self.program.randoms,
                members: Some(&model.members),
            };
            let kinds: Vec<(String, Scalar)> = action
                .call_bindings
                .iter()
                .map(|n| (n.clone(), Scalar::Any))
                .collect();
            let lines: Vec<&EffectDef> = action.effects.iter().filter(|d| is_call(d)).collect();
            let mut args = call.args.clone();
            for line in expand(&lines, &env).map_err(mistake)? {
                let env = Env {
                    args: &args,
                    ..env.with(&[])
                };
                match self
                    .claim(&line, step_calls, &env, &kinds)
                    .map_err(mistake)?
                {
                    Some(b) => args.extend(b),
                    None => {
                        return Err(violation(
                            Kind::Effect,
                            show_line(&line, &env).map_err(mistake)?,
                            self.calls_shown(step_calls),
                        ));
                    }
                }
            }
            extended = Call {
                args,
                ..call.clone()
            };
            &extended
        };
        let env = Env {
            args: &call.args,
            bindings: &[],
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };
        let first = rule(action, &env).map_err(mistake)?;
        if call.reaction.is_none() {
            model.applied.insert((call.index, first.group));
        }
        let group: Vec<&check::Rule> = action
            .rules
            .iter()
            .filter(|r| r.group == first.group)
            .collect();
        if group.len() == 1 {
            return self.check_rule(model, call, response, calls, step_calls, first);
        }
        // Against a real service, what it did must be one of the alternatives, and that one's `afterwards`
        // lines apply (ADR 0031).
        let mut failures = Vec::new();
        for r in group {
            let (mut m, mut c, mut s) = (model.clone(), calls.clone(), step_calls.clone());
            match self.check_rule(&mut m, call, response, &mut c, &mut s, r) {
                Ok(()) => {
                    *model = m;
                    *calls = c;
                    *step_calls = s;
                    return Ok(());
                }
                Err(v) if v.kind == Kind::Specification => return Err(v),
                Err(v) => failures.push(v),
            }
        }
        let n = failures.len();
        let mut first = failures.remove(0);
        first.expected = format!("one of {n} alternatives; the first: {}", first.expected);
        Err(first)
    }

    /// Checks one action's response and effects against one of its rules, and advances the model past it.
    fn check_rule(
        &self,
        model: &mut Model,
        call: &Call,
        response: &Response,
        calls: &mut Vec<ExpectedCall>,
        step_calls: &mut StepCalls,
        rule: &check::Rule,
    ) -> Result<(), Violation> {
        let action = self.action(call);
        let mistake = |e: EvalError| Violation {
            kind: Kind::Specification,
            check: action.name.clone(),
            expected: String::new(),
            observed: e.0,
        };
        let violation = |kind: Kind, expected: String, observed: String| Violation {
            kind,
            check: action.name.clone(),
            expected,
            observed,
        };
        let out_of_memory = |killed: &str| {
            let service = self.program.services.iter().find(|s| s.name == killed);
            let limit = service
                .and_then(|s| s.memory_limit)
                .map_or_else(String::new, |b| format!(" of {}", size(b)));
            let whose = match service {
                Some(s) if self.program.services.len() > 1 => format!("`{}`", s.name),
                _ => "the service".to_string(),
            };
            violation(
                Kind::Resource,
                format!("{whose} works within its `memory_limit`{limit}"),
                format!(
                    "it was killed during `{}`, needing more than its `memory_limit`{limit}",
                    action.name
                ),
            )
        };

        let env = Env {
            args: &call.args,
            bindings: &[],
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };
        // The rule's calls to dependencies imitated from a specification were answered before the service
        // responded, so the response, and the rule's other lines, may use what they bound (ADR 0031).
        let call_lines: Vec<&EffectDef> = rule.effects.iter().filter(|d| is_call(d)).collect();
        let mut called: Vec<(String, Value)> = Vec::new();
        if !call_lines.is_empty() && response.fields.is_ok() {
            for line in expand(&call_lines, &env).map_err(mistake)? {
                let env = env.with(&called);
                match self
                    .claim(&line, step_calls, &env, &rule.bindings)
                    .map_err(mistake)?
                {
                    Some(b) => called.extend(b),
                    None => {
                        return Err(violation(
                            Kind::Effect,
                            show_line(&line, &env).map_err(mistake)?,
                            self.calls_shown(step_calls),
                        ));
                    }
                }
            }
        }
        let env = env.with(&called);

        let fields = match &response.fields {
            Ok(fields) => fields,
            Err(_) if let Some(killed) = &response.out_of_memory => {
                return Err(out_of_memory(killed));
            }
            Err(NoResponse::TimedOut(waited)) => {
                return Err(violation(
                    Kind::Timeout,
                    format!(
                        "a response within {}",
                        value::duration(waited.as_millis() as i64)
                    ),
                    format!("none within {}", value::duration(waited.as_millis() as i64)),
                ));
            }
            Err(NoResponse::Failed(e)) => {
                let expected = show_fields(&rule.fields, &env).map_err(mistake)?;
                return Err(violation(
                    Kind::Response,
                    expected,
                    format!("no response: {e}"),
                ));
            }
        };
        let declared = self.fields_of(action);
        // An opening and a `close` get no response (ADR 0034).
        let responds = action.request.as_ref().is_some_and(|r| !r.opens);
        let expected = show_fields(&rule.fields, &env).map_err(mistake)?;
        let (agrees, observed, response_bound) =
            match_fields(&rule.fields, &rule.bindings, fields, declared, &env).map_err(mistake)?;
        let mut bound = called.clone();
        bound.extend(response_bound);
        let env = env.with(&bound);
        // The postconditions are evaluated before the response is judged, so that a specification that
        // contradicts itself is reported as such rather than as a violation by the service. A rule's
        // postconditions may use its bindings, which exist only once the response, and the effects that
        // bind, have matched.
        let response_binds_all = rule.response_bindings == rule.bindings.len();
        let changes = if rule.bindings.is_empty() || (agrees && response_binds_all) {
            Some(self.changes(model, action, rule, &env).map_err(mistake)?)
        } else {
            None
        };
        if !agrees {
            return Err(violation(Kind::Response, expected, observed));
        }
        if let Some(killed) = &response.out_of_memory {
            return Err(out_of_memory(killed));
        }

        // An opening's bound is how long the framework waited for it, not how long it took (ADR 0034).
        if let Some(d) = &rule.within
            && responds
            && let bound = positive(d, &env).map_err(mistake)?
            && response.elapsed > bound
            && !pbt_runtime::request_times::enabled()
        {
            return Err(violation(
                Kind::Timeout,
                format!(
                    "a response within {}",
                    value::duration(bound.as_millis() as i64)
                ),
                format!("it took {}", elapsed(response.elapsed)),
            ));
        }

        if let Some(w) = &rule.where_
            && !truth(w, &env).map_err(mistake)?
        {
            let values = bound
                .iter()
                .map(|(n, v)| format!("{n} is {v}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(violation(
                Kind::Response,
                format!("{expected} where {}", crate::format::expr(w)),
                format!("{observed}, where {values}"),
            ));
        }

        // Calls to dependencies are checked once the whole step has been (ADR 0038).
        let dependency_defs: Vec<&EffectDef> = rule
            .effects
            .iter()
            .chain(&action.effects)
            .filter(|d| is_dependency(d) && !is_call(d))
            .collect();
        let mut created = Vec::new();
        for line in expand(&dependency_defs, &env).map_err(mistake)? {
            let EffectDefKind::Dependency {
                dependency, binds, ..
            } = &line.def.kind
            else {
                unreachable!("a line about a dependency")
            };
            let deps = &self.program.dependencies;
            let shown = line
                .with(&env, |env| show_def(line.def, env))
                .map_err(mistake)?;
            let mut described = Vec::new();
            for (i, o) in &step_calls.observed {
                let b = line
                    .with(&env, |env| {
                        observation_matches(
                            line.def,
                            &deps[*i].name,
                            o,
                            self.handle_word(*i),
                            env,
                            &rule.bindings,
                        )
                    })
                    .map_err(mistake)?;
                described.push(b);
            }
            let mut fits: Vec<bool> = described.iter().map(Option::is_some).collect();
            // A line that binds, with `any` or by naming what the call created, binds now, from the first
            // call of the step it describes that no other such line took, so that the rule's `afterwards`
            // lines can read it (ADR 0047). Whether every call has its line is checked with the whole step.
            if binds_any(line.def) {
                let found = (0..fits.len()).find(|k| fits[*k] && !step_calls.claimed.contains(k));
                let Some(k) = found else {
                    return Err(violation(
                        Kind::Effect,
                        shown,
                        format!("no call to `{dependency}` that it describes"),
                    ));
                };
                step_calls.claimed.push(k);
                let (i, o) = &step_calls.observed[k];
                created.extend(described[k].take().unwrap_or_default());
                for (slot, name) in binds {
                    if let Some((_, Val::Handle(h))) = o.fields.iter().find(|(n, _)| n == slot) {
                        created.push((name.clone(), self.handle_of(&model.routing, *i, *h)));
                    }
                }
                fits = (0..fits.len()).map(|j| j == k).collect();
            }
            calls.push(ExpectedCall {
                dependency: dependency.clone(),
                fits,
                shown,
            });
        }
        // Which of the step's own `eventually` lines were met in the step itself (ADR 0052).
        let own_met: Vec<bool>;
        // Everything that arrived during the step is the step's (ADR 0053): the events on the sessions, and
        // the services' effects, when they can be observed. Lines about effects that cannot be observed are
        // not checked.
        {
            let effects = match &response.effects {
                None => None,
                Some(Ok(effects)) => Some(effects),
                Some(Err(e)) => {
                    return Err(Violation {
                        kind: Kind::Effect,
                        check: action.name.clone(),
                        expected: "the request's effects".into(),
                        observed: format!("they could not be observed: {e}"),
                    });
                }
            };
            let seen = match step_calls.carried.take() {
                Some(carried) => carried,
                None => {
                    let mut seen = effects.cloned().unwrap_or_default();
                    seen.extend(response.events.iter().cloned().map(Observed::Event));
                    seen
                }
            };
            let all = expand(&effect_defs(action, rule), &env).map_err(mistake)?;
            let later = step_calls.later;
            let (lines, matched): (Vec<Line>, Vec<Option<Duration>>) = all
                .into_iter()
                .enumerate()
                .filter(|(_, l)| effects.is_some() || is_event(l.def))
                .map(|(i, l)| (l, response.matched.get(i).copied().flatten()))
                .unzip();
            // A line with a bound that nothing matched did not happen in time, when everything that did
            // happen is accounted for. When something else happened instead, that is what is wrong.
            let late = |i: usize| -> Result<Option<Violation>, Violation> {
                // The later actions of a delivery were not timed line by line; the step waited out
                // their bounds with the first's.
                let Some(d) = lines[i].def.within.as_ref().filter(|_| !later) else {
                    return Ok(None);
                };
                let bound = lines[i]
                    .with(&env, |env| positive(d, env))
                    .map_err(mistake)?;
                let shown = value::duration(bound.as_millis() as i64);
                let observed = match matched[i] {
                    Some(t) if t <= bound || pbt_runtime::request_times::enabled() => {
                        return Ok(None);
                    }
                    Some(t) => format!("it happened after {}", elapsed(t)),
                    None => format!("none within {shown}"),
                };
                Ok(Some(violation(
                    Kind::Timeout,
                    format!(
                        "{} within {shown}",
                        show_line(&lines[i], &env).map_err(mistake)?
                    ),
                    observed,
                )))
            };
            // What earlier steps still owe may be met by what arrived in this one, and so may what this
            // step owes, seen with the state as it is after the action when that is known (ADR 0052).
            let pair = |effects: &[Observed]| -> Result<Paired, Violation> {
                let defs = &self.program.randoms;
                let mut owed = Vec::new();
                for o in &model.owed {
                    let env = o.env(defs);
                    let line = o.line();
                    let mut row = Vec::new();
                    for e in effects {
                        let fits = effect_matches(&line, e, &env, &o.kinds)
                            .map_err(|e| Violation {
                                kind: Kind::Specification,
                                check: o.action.clone(),
                                expected: String::new(),
                                observed: e.0,
                            })?
                            .is_some();
                        row.push(fits);
                    }
                    owed.push(row);
                }
                let (state, members) = match &changes {
                    Some(changes) => {
                        let (mut state, mut members) = (model.state.clone(), model.members.clone());
                        for c in changes {
                            c.clone().apply(&mut state, &mut members);
                        }
                        (state, members)
                    }
                    None => (model.state.clone(), model.members.clone()),
                };
                let after = Env {
                    state: &state,
                    members: Some(&members),
                    ..env.with(&bound)
                };
                let own = expand(&eventually_defs(action, rule), &after).map_err(mistake)?;
                for line in &own {
                    let mut row = Vec::new();
                    for e in effects {
                        row.push(
                            effect_matches(line, e, &after, &rule.bindings)
                                .map_err(mistake)?
                                .is_some(),
                        );
                    }
                    owed.push(row);
                }
                match_effects(&lines, effects, &env, &rule.bindings, &owed).map_err(mistake)
            };
            let mut paired = pair(&seen)?;
            // What this action of a delivery cannot account for is the next one's (ADR 0038).
            if let Err(u) = &paired
                && u.lines.is_empty()
                && step_calls.more_to_come
            {
                let mut kept = Vec::new();
                let mut leftover = Vec::new();
                for (j, o) in seen.iter().enumerate() {
                    if u.unaccounted_at.contains(&j) {
                        leftover.push(o.clone());
                    } else {
                        kept.push(o.clone());
                    }
                }
                step_calls.carried = Some(leftover);
                paired = pair(&kept)?;
            }
            match paired {
                Ok((more, met)) => {
                    for i in 0..lines.len() {
                        if let Some(v) = late(i)? {
                            return Err(v);
                        }
                    }
                    bound.extend(more);
                    let earlier = model.owed.len();
                    own_met = met[earlier..].to_vec();
                    let mut k = 0;
                    model.owed.retain(|_| {
                        k += 1;
                        !met[k - 1]
                    });
                }
                Err(unpaired) => {
                    if !unpaired.unaccounted
                        && unpaired
                            .lines
                            .iter()
                            .all(|&i| lines[i].def.within.is_some())
                        && let Some(v) = late(unpaired.lines[0])?
                    {
                        return Err(v);
                    }
                    // An event no line takes is the same failure whichever step it arrived during, so
                    // the check is named after the action that opened its session, for shrinking to keep
                    // it.
                    let opener = match &unpaired.first_unaccounted {
                        Some(Observed::Event(e)) => model
                            .opened_by
                            .iter()
                            .find(|(h, _)| *h == e.handle)
                            .map(|(_, a)| a.clone()),
                        _ => None,
                    };
                    let mut v = violation(Kind::Effect, unpaired.expected, unpaired.observed);
                    if let Some(opener) = opener {
                        v.check = opener;
                    }
                    return Err(v);
                }
            }
        }
        bound.extend(created);
        let env = Env {
            args: &call.args,
            bindings: &bound,
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };

        let changes = match changes {
            Some(changes) => changes,
            None => self.changes(model, action, rule, &env).map_err(mistake)?,
        };
        for change in changes {
            change.apply(&mut model.state, &mut model.members);
        }
        // What the step owes after later steps, seeing the state as it is after the action (ADR 0052).
        let env = Env {
            args: &call.args,
            bindings: &bound,
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };
        let owed = expand(&eventually_defs(action, rule), &env).map_err(mistake)?;
        let owed: Vec<Owed> = owed
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !own_met.get(*i).copied().unwrap_or(false))
            .map(|(_, l)| Owed {
                step: model.step,
                action: action.name.clone(),
                met: false,
                def: l.def.clone(),
                each: l.each,
                args: call.args.clone(),
                bindings: bound.clone(),
                state: model.state.clone(),
                members: model.members.clone(),
                kinds: rule.bindings.clone(),
            })
            .collect();
        model.owed.extend(owed);
        // Which step made what the dependencies now owe, for reports (ADR 0052).
        for (d, inst) in model.infra.iter().enumerate() {
            if let Some(s) = spec_imitation(&**inst) {
                for o in &s.owed {
                    model.caused.entry((d, o.id)).or_insert_with(|| {
                        (
                            model.step,
                            action
                                .reaction
                                .clone()
                                .unwrap_or_else(|| action.name.clone()),
                        )
                    });
                }
            }
        }
        for inv in &self.program.invariants {
            check_invariant(inv, &action.name, model, &self.program.randoms)?;
        }
        Ok(())
    }
}

impl Spec {
    /// Takes the first call of the step to a dependency imitated from a specification that `line` matches
    /// and no other line has taken: what the line binds, or `None` when there is none (ADR 0031).
    fn claim(
        &self,
        line: &Line,
        step_calls: &mut StepCalls,
        env: &Env,
        kinds: &[(String, Scalar)],
    ) -> Result<Option<Vec<(String, Value)>>, EvalError> {
        let deps = &self.program.dependencies;
        for (k, (i, o)) in step_calls.observed.iter().enumerate() {
            if step_calls.claimed.contains(&k) || deps[*i].spec.is_none() {
                continue;
            }
            if let Some(b) = call_matches(line, &deps[*i].name, o, env, kinds)? {
                step_calls.claimed.push(k);
                return Ok(Some(b));
            }
        }
        Ok(None)
    }

    /// The step's calls to dependencies imitated from a specification that no line has taken, as a report
    /// shows them.
    fn calls_shown(&self, step_calls: &StepCalls) -> String {
        let deps = &self.program.dependencies;
        let shown: Vec<String> = step_calls
            .observed
            .iter()
            .enumerate()
            .filter(|(k, (i, _))| !step_calls.claimed.contains(k) && deps[*i].spec.is_some())
            .map(|(_, (i, o))| show_spec_call(&deps[*i].name, o))
            .collect();
        if shown.is_empty() {
            "no such call".to_string()
        } else {
            shown.join("; ")
        }
    }
}

/// How many obligations settling sends before it gives up, so that a service and a dependency that keep
/// owing each other cannot hold a test case forever.
const SETTLE_STEPS: usize = 100;

/// What dependencies imitated from a specification owe the service (ADR 0052).
impl Spec {
    /// Everything they have owed so far, with how many times each has been sent.
    fn owed_by_dependencies<'a>(
        &self,
        model: &'a Model,
    ) -> Vec<(usize, &'a spec_imitation::Obligation, u32)> {
        let mut out = Vec::new();
        for (d, inst) in model.infra.iter().enumerate() {
            if let Some(s) = spec_imitation(&**inst) {
                for o in &s.owed {
                    let n = model.sent.get(&(d, o.id)).copied().unwrap_or(0);
                    out.push((d, o, n));
                }
            }
        }
        out
    }

    /// The obligation `id` of dependency `d`, as the model last saw it.
    fn obligation(&self, model: &Model, d: usize, id: usize) -> spec_imitation::Obligation {
        spec_imitation(&*model.infra[d])
            .and_then(|s| s.owed.iter().find(|o| o.id == id))
            .cloned()
            .expect("an obligation the model knows")
    }

    /// The randoms of dependency `d`'s specification.
    fn spec_defs(&self, d: usize) -> &[RandomDef] {
        &self.program.dependencies[d]
            .spec
            .as_ref()
            .expect("a dependency imitated from its specification")
            .program
            .randoms
    }

    /// A step in which dependency `d` sends obligation `o`, as a report names it, such as
    /// `provider: POST /webhooks/provider (from create#1)`.
    fn owed_call(&self, model: &Model, d: usize, o: &spec_imitation::Obligation, now: i64) -> Call {
        let dep = &self.program.dependencies[d];
        let shown = match o.sending(self.spec_defs(d), now) {
            Ok(s) => format!("{} {}", s.method, s.path),
            Err(_) => o.action.clone(),
        };
        let cause = match model.caused.get(&(d, o.id)) {
            Some((step, action)) => format!(" (from {action}#{step})"),
            None => String::new(),
        };
        Call {
            action: format!("{}: {shown}{cause}", dep.name),
            args: Vec::new(),
            index: 0,
            now,
            delivery: None,
            new_environment: false,
            routing: Vec::new(),
            chosen: Vec::new(),
            departures: Vec::new(),
            disconnect: 0,
            owed: Some((d, o.id)),
            reaction: None,
            delivered: None,
            untaken: false,
            imitated: None,
            contents: Vec::new(),
        }
    }

    /// Sends what the step's dependency owes to the port its URL names, and takes what the service did.
    fn run_owed(&self, ports: &mut Ports, model: &Model, call: &Call) -> Response {
        let (d, id) = call.owed.expect("an obligation");
        let o = self.obligation(model, d, id);
        let sending = o
            .sending(self.spec_defs(d), call.now)
            .unwrap_or_else(|e| spec_error(&call.action, EvalError(e)));
        let Ports {
            by_name,
            sessions,
            infra,
            ..
        } = ports;
        if let Some(infra) = infra.as_ref() {
            infra.advance(call.now);
        }
        let args = vec![
            ("METHOD".to_string(), Arg::Word(sending.method.clone())),
            ("path".to_string(), Arg::Text(sending.path.clone())),
            ("headers".to_string(), Arg::Headers(sending.headers.clone())),
            ("body".to_string(), Arg::Text(sending.body.clone())),
        ];
        let mut start = Instant::now();
        if !by_name.contains_key(&sending.host) {
            spec_error(
                &call.action,
                EvalError(format!(
                    "`{}` sends to `{}`, which is not a port of a service; its URL names one as `{{<service>.<port>}}`",
                    self.program.dependencies[d].name, sending.host
                )),
            );
        }
        let fields = match set_clocks(by_name, call.now) {
            Err(e) => Err(NoResponse::Failed(format!(
                "the service's clock could not be set: {e}"
            ))),
            Ok(()) => match by_name
                .get_mut(&sending.host)
                .expect("found above")
                .connect()
            {
                Err(e) => Err(NoResponse::Failed(e.to_string())),
                Ok(mut stream) => {
                    start = Instant::now();
                    exchange(
                        &mut *stream,
                        "http",
                        &args,
                        &self.program.settings,
                        start + IO_TIMEOUT,
                    )
                    .map_err(NoResponse::Failed)
                }
            },
        };
        let elapsed = start.elapsed();
        wait_until_quiet(by_name, Instant::now() + IO_TIMEOUT);
        let env = Env {
            args: &[],
            bindings: &[],
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };
        let arrived = await_step(by_name, sessions, (&[], &[], None), &env, &[], start);
        let out_of_memory = killed(by_name);
        let thrashed = thrashed(by_name);
        let infra = infra.as_ref().map(|infra| {
            self.infra_step(
                infra,
                Instant::now() + IO_TIMEOUT,
                IO_TIMEOUT,
                Vec::new(),
                None,
            )
        });
        Response {
            fields,
            elapsed,
            effects: arrived.effects,
            matched: Vec::new(),
            out_of_memory,
            thrashed,
            start,
            events: arrived.events,
            infra,
            platform: Vec::new(),
        }
    }

    /// Checks a step in which a dependency sent what it owes: it meets the service's `eventually … from`
    /// line for it, whose block says what the service does each time it comes (ADR 0052).
    fn check_owed(
        &self,
        model: &mut Model,
        call: &Call,
        response: &Response,
    ) -> Result<(), Violation> {
        let (d, id) = call.owed.expect("an obligation");
        *model.sent.entry((d, id)).or_default() += 1;
        let dep = &self.program.dependencies[d];
        let o = self.obligation(model, d, id);
        let mistake = |observed: String| Violation {
            kind: Kind::Specification,
            check: call.action.clone(),
            expected: String::new(),
            observed,
        };
        let sending = o.sending(self.spec_defs(d), call.now).map_err(mistake)?;
        let occurrence = Observed::Effect(Effect::Connection {
            destination: sending.host.clone(),
            received: Received::Http {
                method: sending.method.clone(),
                path: sending.path.clone(),
                headers: sending.headers.clone(),
                body: sending.body.clone().into_bytes(),
            },
            at: None,
        });
        let defs = &self.program.randoms;
        let mut found = None;
        for (k, owed) in model.owed.iter().enumerate() {
            let from_dep = matches!(
                &owed.def.kind,
                EffectDefKind::Http { from: Some(f), .. } if *f == dep.name
            );
            if !from_dep {
                continue;
            }
            let env = owed.env(defs);
            if let Some(b) = effect_matches(&owed.line(), &occurrence, &env, &owed.kinds)
                .map_err(|e| mistake(e.0))?
            {
                found = Some((k, b));
                break;
            }
        }
        // What a dependency owes and no line expects: the specifications disagree (ADR 0052).
        let Some((k, bound)) = found else {
            return Err(mistake(format!(
                "`{}` sent {} {} to `{}` with body {}, which no `eventually … from {}` line of the specification expects; the two specifications must agree",
                dep.name, sending.method, sending.path, sending.host, sending.body, dep.name
            )));
        };
        model.owed[k].met = true;
        let owed = model.owed[k].clone();
        let Some(r) = owed.def.block else {
            return Ok(());
        };
        let mut args = owed.args.clone();
        args.extend(owed.bindings.iter().cloned());
        args.extend(owed.each.iter().cloned());
        args.extend(bound);
        let reaction = Call {
            args,
            owed: None,
            reaction: Some(r),
            delivered: None,
            untaken: false,
            imitated: None,
            contents: Vec::new(),
            ..call.clone()
        };
        let name = self.program.reactions[r].name.clone();
        self.check_step(model, &reaction, response)
            .map_err(|mut v| {
                if v.check == name {
                    v.check = owed.action.clone();
                }
                v
            })
    }

    /// Sends, in order, everything the dependencies still owe and have never sent, as steps of their own,
    /// when the test case has run its last step (ADR 0052).
    fn send_owed(&self, ports: &mut Ports, model: &mut Model) -> Result<(), Violation> {
        for _ in 0..SETTLE_STEPS {
            let next = self
                .owed_by_dependencies(model)
                .into_iter()
                .find(|(_, _, n)| *n == 0)
                .map(|(d, o, _)| (d, o.clone()));
            let Some((d, o)) = next else {
                return Ok(());
            };
            let Value::Time(now) = model.state[NOW] else {
                unreachable!("checked: `now` is a time")
            };
            let call = self.owed_call(model, d, &o, now);
            let mut c = Choices::replay(&[]);
            let response = self.run(ports, model, &call, &mut c);
            self.check(model, &call, &response).map_err(|mut v| {
                v.observed = format!(
                    "{}, when `{}` was sent at settling",
                    v.observed, call.action
                );
                v
            })?;
        }
        Ok(())
    }
}

/// How many times the framework draws an operation's values again when its dependency refuses them.
const REFUSED_ATTEMPTS: usize = 10;

/// Imitated dependencies (ADR 0038).
impl Spec {
    /// Performs an operation that delivers nothing on a copy of its dependency's state, with the test
    /// case's choices: the choices it made and its departures, or `Err` with why, when the dependency
    /// refuses these values. A mistake in the specification is reported at once.
    fn try_operation(
        &self,
        infra: &[Box<dyn Instance>],
        op: &check::OperationDef,
        args: &[(String, Value)],
        now: i64,
        c: &mut Choices,
    ) -> Result<(Vec<u64>, Vec<&'static str>), String> {
        let no_state = self.outputs_state();
        let env = Env {
            args,
            bindings: &[],
            state: &no_state,
            defs: &self.program.randoms,
            members: None,
        };
        let mut values = Vec::new();
        for (n, e) in &op.args {
            let v = eval(e, &env).unwrap_or_else(|e| spec_error(&op.operation, e));
            values.push((n.clone(), to_val(&v)));
        }
        let d = self.dependency_index(&op.dependency);
        let mut state = infra[d].clone_box();
        let mut chooser = Recording {
            c,
            drawn: Vec::new(),
            departures: Vec::new(),
        };
        match state.perform(now, &op.operation, &op.resource, &values, &mut chooser) {
            // An imitation that names what its choices made, such as a forged token's defect, speaks for
            // them; otherwise the report names the choice points that departed (ADR 0049).
            Ok(performed) if !performed.departures.is_empty() => {
                Ok((chooser.drawn, performed.departures))
            }
            Ok(_) => Ok((chooser.drawn, chooser.departures)),
            Err(Refusal::Refused(why)) => Err(why),
            Err(Refusal::Mistake(e)) => spec_error(&op.operation, EvalError(e)),
        }
    }

    /// Whether service `name` is a Lambda function (ADR 0043).
    fn is_function(&self, name: &str) -> bool {
        self.program
            .services
            .iter()
            .any(|s| s.name == name && s.lambda.is_some())
    }

    /// The function whose event source reads queue `resource` of dependency `dependency`, if one does.
    fn event_source_function(&self, dependency: &str, resource: &str) -> Option<&str> {
        self.program.services.iter().find_map(|s| {
            let lambda = s.lambda.as_ref()?;
            lambda
                .event_sources
                .iter()
                .any(|e| e.dependency == dependency && e.queue == resource)
                .then_some(s.name.as_str())
        })
    }

    /// Whether a target of a dependency names service `name`, which its platform then invokes
    /// asynchronously (ADR 0047).
    pub fn is_target(&self, name: &str) -> bool {
        self.program.dependencies.iter().any(|d| {
            d.resources.iter().any(|r| {
                r.kind == "target"
                    && r.settings
                        .iter()
                        .any(|(n, v)| n == "function" && *v == Val::Text(name.to_string()))
            })
        })
    }

    /// Whether a resource of a dependency names service `name` as a function it invokes: an EventBridge
    /// target (ADR 0047) or a gateway's route (ADR 0048).
    pub fn is_invoked_by(&self, name: &str) -> bool {
        self.program.dependencies.iter().any(|d| {
            d.resources.iter().any(|r| {
                r.settings
                    .iter()
                    .any(|(n, v)| n == "function" && *v == Val::Text(name.to_string()))
            })
        })
    }

    /// The function a delivery's resource, a target, names, if it names one (ADR 0047).
    fn function_target(&self, op: &check::OperationDef) -> Option<&str> {
        let d = &self.program.dependencies[self.dependency_index(&op.dependency)];
        d.resources
            .iter()
            .find(|r| r.name == op.resource && r.kind == "target")?
            .settings
            .iter()
            .find_map(|(n, v)| match v {
                Val::Text(f) if n == "function" => Some(f.as_str()),
                _ => None,
            })
    }

    /// The routing state at the start of a test case: an empty asynchronous invocation queue for each
    /// function a target names (ADR 0047).
    fn initial_routing(&self) -> infra::Routing {
        let queues = self
            .program
            .services
            .iter()
            .filter(|s| self.is_target(&s.name))
            .filter_map(|s| {
                let l = s.lambda.as_ref()?;
                Some((
                    s.name.clone(),
                    crate::asynchronous::Queue::new(
                        &s.name,
                        &l.region,
                        l.maximum_retry_attempts,
                        l.maximum_event_age.as_millis() as i64,
                        l.on_failure.clone(),
                    ),
                ))
            })
            .collect();
        infra::Routing {
            aliases: BTreeMap::new(),
            queues,
        }
    }

    /// The dependencies' states and the routing state once what they hold for others has been routed at
    /// the start of a step, on copies, with the choices drawn for it (ADR 0047).
    fn routed(
        &self,
        model: &Model,
        c: &mut Choices,
        now: i64,
    ) -> (Vec<Box<dyn Instance>>, infra::Routing, Vec<u64>) {
        let mut states = model.infra.clone();
        let mut routing = model.routing.clone();
        let drawn = self.route(&mut states, &mut routing, c, now);
        (states, routing, drawn)
    }

    /// Routes what the dependencies `states` hold for one another, where they are, and returns the choices
    /// routing drew.
    pub(super) fn route(
        &self,
        states: &mut [Box<dyn Instance>],
        routing: &mut infra::Routing,
        c: &mut Choices,
        now: i64,
    ) -> Vec<u64> {
        if states.is_empty() {
            return Vec::new();
        }
        let mut chooser = Recording {
            c,
            drawn: Vec::new(),
            departures: Vec::new(),
        };
        let mut instances: Vec<&mut (dyn Instance + 'static)> =
            states.iter_mut().map(|s| &mut **s).collect();
        infra::route_all(
            &mut instances,
            routing,
            &self.program.dependencies,
            now,
            &mut chooser,
        )
        .unwrap_or_else(|e| spec_error("routing", EvalError(e)));
        chooser.drawn
    }

    /// A dependency's own handle as the model holds it: the handle of what was first forwarded, when it is
    /// what a forward made (ADR 0047).
    fn handle_of(&self, routing: &infra::Routing, d: usize, local: u64) -> Value {
        let (origin, n) = routing.origin(d, local);
        Value::Handle(self.handle_word(origin).to_string(), n as u32)
    }

    /// A value dependency `d` gives, as the model holds it, its handles followed back through forwards.
    fn val_of(&self, routing: &infra::Routing, d: usize, v: &Val) -> Value {
        match v {
            Val::Handle(n) => self.handle_of(routing, d, *n),
            other => from_val(other, self.handle_word(d)),
        }
    }

    fn dependency_index(&self, name: &str) -> usize {
        self.program
            .dependencies
            .iter()
            .position(|d| d.name == name)
            .expect("checked: a dependency")
    }

    /// What dependency `i`'s handles are called, such as `message`.
    fn handle_word(&self, i: usize) -> &'static str {
        if self.program.dependencies[i].spec.is_some() {
            return "call";
        }
        crate::imitation::imitation(&self.program.dependencies[i].imitation)
            .expect("checked: a known imitation")
            .declaration()
            .handle
    }

    /// Puts what each dependency holds of each resource in `state`, as `<dependency>.<resource>`.
    /// Reads into `state` what the dependencies hold, of what the specification's expressions read.
    fn read_infra(&self, infra: &[Box<dyn Instance>], state: &mut BTreeMap<String, Value>) {
        let reads = &self.program.dependency_reads;
        for (i, d) in self.program.dependencies.iter().enumerate() {
            // A dependency imitated from its specification holds its states (ADR 0031).
            if let Some(imitation) = spec_imitation(&*infra[i]) {
                for (name, v) in imitation.states() {
                    let n = format!("{}.{name}", d.name);
                    if reads.contains(&n) {
                        state.insert(n, v.clone());
                    }
                }
                continue;
            }
            let handle = self.handle_word(i);
            for r in &d.resources {
                let n = format!("{}.{}", d.name, r.name);
                if reads.contains(&n) {
                    state.insert(n, from_val(&infra[i].read(&r.name), handle));
                }
            }
        }
    }

    /// What an action whose stimulus is operation `op` takes of `value`, delivered, whose putting operation
    /// had the fields `put` (ADR 0038, 0062): its arguments and what its patterns bind, or `None` when it
    /// does not take it. An action takes what its argument can be drawn as, with `one of`, and what meets
    /// its patterns.
    #[allow(clippy::too_many_arguments)]
    fn takes(
        &self,
        op: &check::OperationDef,
        value: &Value,
        put: Option<&[(String, Val)]>,
        state: &BTreeMap<String, Value>,
        members: &BTreeMap<String, Vec<Value>>,
        defs: &[RandomDef],
        handle: &str,
    ) -> Result<Option<Vec<(String, Value)>>, EvalError> {
        let delivers = op.delivers.as_ref().expect("an operation that delivers");
        let mut args = Vec::new();
        if let Some((param, from)) = &delivers.drawn {
            let held = match &state[from] {
                Value::Map(m) => m.contains_key(value),
                Value::Set(s) => s.contains(value),
                _ => false,
            };
            if !held {
                return Ok(None);
            }
            args.push((param.clone(), value.clone()));
        }
        if let Some(handle) = &delivers.handle {
            args.push((handle.clone(), value.clone()));
        }
        if delivers.reads.is_empty() {
            return Ok(Some(args));
        }
        let Some(put) = put else {
            return Ok(None);
        };
        let env = Env {
            args: &args,
            bindings: &[],
            state,
            defs,
            members: Some(members),
        };
        let kinds: Vec<(String, Scalar)> = delivers
            .binds
            .iter()
            .map(|n| (n.clone(), Scalar::Any))
            .collect();
        let mut bound = Vec::new();
        for (field, pattern) in &delivers.reads {
            let Some((_, v)) = put.iter().find(|(n, _)| n == field) else {
                return Ok(None);
            };
            if !field_matches(pattern, &from_val(v, handle), &env, &kinds, &mut bound)? {
                return Ok(None);
            }
        }
        if let Some(w) = &delivers.where_ {
            let mut all = args.clone();
            all.extend(bound.iter().cloned());
            let env = Env {
                args: &all,
                ..env.with(&[])
            };
            if !truth(w, &env)? {
                return Ok(None);
            }
        }
        args.extend(bound);
        Ok(Some(args))
    }

    /// The resources of the run's dependencies from which a consumer of a dependency imitated from its
    /// specification can take something now, in the order the consumers are declared (ADR 0061).
    fn imitated_waiting(&self, routed: &[Box<dyn Instance>]) -> Vec<(usize, String)> {
        let mut out: Vec<(usize, String)> = Vec::new();
        for ic in &self.program.imitated_consumers {
            let d = self.dependency_index(&ic.dependency);
            let here = (d, ic.resource.clone());
            if !out.contains(&here) && routed[d].ready(pbt_sqs::TAKE, &ic.resource) {
                out.push(here);
            }
        }
        out
    }

    /// A step in which a consumer of a dependency imitated from its specification takes what reached
    /// resource `resource` of dependency `d` (ADR 0061): what is taken is the imitation's pick, made on a
    /// copy of its state with the test case's choices, and goes to the consumer that takes it.
    #[allow(clippy::too_many_arguments)]
    fn imitated_delivery(
        &self,
        model: &Model,
        routed: &[Box<dyn Instance>],
        routing: &infra::Routing,
        d: usize,
        resource: &str,
        c: &mut Choices,
        now: i64,
    ) -> Call {
        let mut chooser = Recording {
            c,
            drawn: Vec::new(),
            departures: Vec::new(),
        };
        let mut state = routed[d].clone_box();
        let performed = state
            .perform(now, pbt_sqs::TAKE, resource, &[], &mut chooser)
            .unwrap_or_else(|r| spec_error("an imitated consumer", refusal(r)));
        let (take, mut departures) = (chooser.drawn, chooser.departures);
        departures.extend(
            performed
                .departures
                .iter()
                .filter(|p| !departures.contains(p))
                .collect::<Vec<_>>(),
        );
        let Some(Val::Handle(n)) = performed.delivered.first() else {
            spec_error(
                "an imitated consumer",
                EvalError(format!("nothing was taken from `{resource}`")),
            );
        };
        let origin = routing.origin(d, *n);
        let value = self.handle_of(routing, origin.0, origin.1);
        let put = routed[origin.0].put(origin.1);
        let mut takers = Vec::new();
        for (k, ic) in self.program.imitated_consumers.iter().enumerate() {
            if self.dependency_index(&ic.dependency) != d || ic.resource != resource {
                continue;
            }
            let s = self.dependency_index(&ic.spec);
            let Some(imitation) = spec_imitation(&*routed[s]) else {
                continue;
            };
            let (spec_state, members) = imitation.model();
            let spec = self.program.dependencies[s]
                .spec
                .as_ref()
                .expect("a specification");
            let action = &spec.program.actions[ic.action];
            let op = action.operation.as_ref().expect("a delivery");
            match self.takes(
                op,
                &value,
                put.as_deref(),
                spec_state,
                members,
                &spec.program.randoms,
                "message",
            ) {
                Ok(Some(args)) => takers.push((k, args)),
                Ok(None) => {}
                Err(e) => spec_error(&action.name, e),
            }
        }
        if takers.len() > 1 {
            let names: Vec<String> = takers
                .iter()
                .map(|(k, _)| {
                    let ic = &self.program.imitated_consumers[*k];
                    let spec = self.program.dependencies[self.dependency_index(&ic.spec)]
                        .spec
                        .as_ref()
                        .expect("a specification");
                    format!("`{}`", spec.program.actions[ic.action].name)
                })
                .collect();
            spec_error(
                "an imitated consumer",
                EvalError(format!(
                    "{value} on `{resource}` is taken by more than one action: {}",
                    names.join(", ")
                )),
            );
        }
        let consumer = takers.pop();
        let spec_name = consumer
            .as_ref()
            .map(|(k, _)| self.program.imitated_consumers[*k].spec.clone())
            .or_else(|| {
                self.program
                    .imitated_consumers
                    .iter()
                    .find(|ic| {
                        self.dependency_index(&ic.dependency) == d && ic.resource == resource
                    })
                    .map(|ic| ic.spec.clone())
            })
            .unwrap_or_default();
        let label = put
            .as_ref()
            .and_then(|f| f.iter().find(|(n, _)| n == "detail_type"))
            .and_then(|(_, v)| match v {
                Val::Text(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap_or_else(|| value.to_string());
        let cause = match model.put_by.get(&value) {
            Some((step, action, _)) => format!(" (from {action}#{step})"),
            None => String::new(),
        };
        Call {
            action: format!("{spec_name}: deliver {label}{cause}"),
            args: Vec::new(),
            index: 0,
            now,
            delivery: None,
            new_environment: false,
            routing: Vec::new(),
            chosen: Vec::new(),
            departures,
            disconnect: 0,
            owed: None,
            reaction: None,
            untaken: consumer.is_none(),
            contents: Vec::new(),
            delivered: Some(value),
            imitated: Some(Imitated {
                dependency: d,
                resource: resource.to_string(),
                take,
                consumer,
            }),
        }
    }

    /// Runs a step in which a consumer of a dependency imitated from its specification takes what reached
    /// its queue (ADR 0061): the message is taken, and the imitation applies the consumer's rule.
    fn run_imitated(&self, ports: &mut Ports, call: &Call) -> Response {
        let imitated = call.imitated.as_ref().expect("an imitated delivery");
        let mut response = Response::without_request(ports.sessions.take());
        let Some(infra) = &ports.infra else {
            return response;
        };
        infra.advance(call.now);
        infra
            .route(&mut Replay {
                choices: &call.routing,
                at: 0,
            })
            .unwrap_or_else(|e| spec_error(&call.action, EvalError(e)));
        infra
            .perform(
                imitated.dependency,
                pbt_sqs::TAKE,
                &imitated.resource,
                &[],
                &mut Replay {
                    choices: &imitated.take,
                    at: 0,
                },
            )
            .unwrap_or_else(|r| spec_error(&call.action, refusal(r)));
        if let Some((k, args)) = &imitated.consumer {
            let ic = &self.program.imitated_consumers[*k];
            let s = self.dependency_index(&ic.spec);
            let spec = self.program.dependencies[s]
                .spec
                .as_ref()
                .expect("a specification");
            let args: Vec<(String, Val)> =
                args.iter().map(|(n, v)| (n.clone(), to_val(v))).collect();
            infra
                .perform(
                    s,
                    "deliver",
                    &spec.program.actions[ic.action].name,
                    &args,
                    &mut pbt_imitation::WellBehaved,
                )
                .unwrap_or_else(|r| spec_error(&call.action, refusal(r)));
        }
        let start = Instant::now();
        response.infra =
            Some(self.infra_step(infra, start + IO_TIMEOUT, IO_TIMEOUT, Vec::new(), None));
        response
    }

    /// Checks a step in which a consumer of a dependency imitated from its specification took what reached
    /// its queue (ADR 0061). What no consumer takes breaks what they rely on (ADR 0062).
    fn check_imitated(
        &self,
        model: &mut Model,
        call: &Call,
        response: &Response,
    ) -> Result<(), Violation> {
        let imitated = call.imitated.as_ref().expect("an imitated delivery");
        if let Some(step) = &response.infra {
            model.infra = step.snapshot.clone();
            model.routing = step.routing.clone();
            let mut state = std::mem::take(&mut model.state);
            self.read_infra(&model.infra, &mut state);
            model.state = state;
            for (i, d) in self.program.dependencies.iter().enumerate() {
                if let Some(mistake) =
                    spec_imitation(&*step.snapshot[i]).and_then(|s| s.mistakes.last())
                {
                    return Err(Violation {
                        kind: Kind::Specification,
                        check: call.action.clone(),
                        expected: String::new(),
                        observed: format!("in `{}`'s specification: {mistake}", d.name),
                    });
                }
            }
        }
        self.record_puts(model, &call.action, &[]);
        model.step += 1;
        if !call.untaken {
            return Ok(());
        }
        let value = call.delivered.clone().expect("what was taken");
        let what = self.shown_put(model, &value);
        let dep = &self.program.dependencies[imitated.dependency].name;
        let consumers: Vec<String> = self
            .program
            .imitated_consumers
            .iter()
            .filter(|ic| ic.dependency == *dep && ic.resource == imitated.resource)
            .map(|ic| {
                let spec = self.program.dependencies[self.dependency_index(&ic.spec)]
                    .spec
                    .as_ref()
                    .expect("a specification");
                format!("`{}`'s `{}`", ic.spec, spec.program.actions[ic.action].name)
            })
            .collect();
        let consumer = format!(
            "`{dep}.{}`'s consumers ({})",
            imitated.resource,
            consumers.join(", ")
        );
        let check = format!("{dep} take on {}", imitated.resource);
        Err(match model.put_by.get(&value) {
            Some((step, action, true)) => Violation {
                kind: Kind::Effect,
                check,
                expected: format!(
                    "what the service puts that reaches {consumer} is what one of them takes"
                ),
                observed: format!(
                    "{what}, put during step {step} (`{action}`), is taken by none of them"
                ),
            },
            Some((step, action, false)) => Violation {
                kind: Kind::Specification,
                check,
                expected: String::new(),
                observed: format!(
                    "{what}, put by `{action}` at step {step}, reaches {consumer}, and none of them takes it"
                ),
            },
            None => Violation {
                kind: Kind::Specification,
                check,
                expected: String::new(),
                observed: format!("{what} reaches {consumer}, and none of them takes it"),
            },
        })
    }

    /// A step in which a dependency delivers to the service (ADR 0038). What it delivers is its pick, made
    /// on a copy of its state with the test case's choices; each thing delivered goes to the action whose
    /// argument can be drawn as it.
    fn delivery(
        &self,
        model: &Model,
        infra: &[Box<dyn Instance>],
        routing: &infra::Routing,
        index: usize,
        c: &mut Choices,
        now: i64,
    ) -> Call {
        let actions = &self.program.actions;
        let op = actions[index].operation.as_ref().expect("an operation");
        let d = self.dependency_index(&op.dependency);
        let mut chooser = Recording {
            c,
            drawn: Vec::new(),
            departures: Vec::new(),
        };
        // A function target's events are its platform's to deliver, one in each invocation (ADR 0047).
        let function = self.function_target(op);
        // Each thing delivered, as the model holds it, and the dependency and handle of what was first put.
        type Delivered = Vec<(Value, (usize, u64))>;
        let (delivered, forced): (Delivered, Vec<&'static str>) = match function {
            Some(f) => {
                let mut queue = routing.queues[f].clone();
                let (i, forced) = queue.deliver(now, &mut chooser);
                let (origin, _) = queue.event(i);
                let forced = if forced {
                    vec!["redelivery"]
                } else {
                    Vec::new()
                };
                let origin = routing.origin(origin.0, origin.1);
                (
                    vec![(self.handle_of(routing, origin.0, origin.1), origin)],
                    forced,
                )
            }
            None => {
                let mut state = infra[d].clone_box();
                let performed = state
                    .perform(now, &op.operation, &op.resource, &[], &mut chooser)
                    .unwrap_or_else(|r| spec_error(&actions[index].name, refusal(r)));
                let delivered = performed
                    .delivered
                    .iter()
                    .map(|v| {
                        let origin = match v {
                            Val::Handle(n) => routing.origin(d, *n),
                            _ => (d, u64::MAX),
                        };
                        (self.val_of(routing, d, v), origin)
                    })
                    .collect();
                (delivered, performed.departures)
            }
        };
        let (choices, mut departures) = (chooser.drawn, chooser.departures);
        for d in &forced {
            if !departures.contains(d) {
                departures.insert(0, d);
            }
        }
        let mut calls: Vec<Call> = delivered
            .iter()
            .map(|(value, origin)| {
                let value = value.clone();
                let mut takers = Vec::new();
                for (j, other) in actions.iter().enumerate() {
                    let Some(other_op) = &other.operation else {
                        continue;
                    };
                    if other_op.delivers.is_none()
                        || other_op.dependency != op.dependency
                        || other_op.operation != op.operation
                        || other_op.resource != op.resource
                    {
                        continue;
                    }
                    let put = infra[origin.0].put(origin.1);
                    let handle = self.handle_word(self.dependency_index(&other_op.dependency));
                    let taken = self.takes(
                        other_op,
                        &value,
                        put.as_deref(),
                        &model.state,
                        &model.members,
                        &self.program.randoms,
                        handle,
                    );
                    match taken {
                        Ok(Some(args)) => takers.push((j, args)),
                        Ok(None) => {}
                        Err(e) => spec_error(&other.name, e),
                    }
                }
                let (j, args, untaken) = match takers.len() {
                    1 => {
                        let (j, args) = takers.remove(0);
                        (j, args, false)
                    }
                    // What no action takes is still delivered; the step reports it (ADR 0062).
                    0 => (index, Vec::new(), true),
                    _ => spec_error(
                        &actions[index].name,
                        EvalError(format!(
                            "`{}` delivered {value} on `{}`, which more than one action takes: {}",
                            op.dependency,
                            op.resource,
                            takers
                                .iter()
                                .map(|(j, _)| format!("`{}`", actions[*j].name))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )),
                    ),
                };
                Call {
                    action: actions[j].name.clone(),
                    args,
                    index: j,
                    now,
                    delivery: None,
                    new_environment: false,
                    routing: Vec::new(),
                    chosen: Vec::new(),
                    departures: Vec::new(),
                    disconnect: 0,
                    owed: None,
                    reaction: None,
                    delivered: Some(value),
                    untaken,
                    imitated: None,
                    contents: Vec::new(),
                }
            })
            .collect();
        // A function that an event source invokes with the delivery may get a new execution environment
        // first, as Lambda may give it one before any invocation (ADR 0043).
        let mut new_environment = None;
        if let Some(function) =
            function.or_else(|| self.event_source_function(&op.dependency, &op.resource))
            && c.draw(1) == 1
        {
            new_environment = Some(function.to_string());
            departures.push(NEW_ENVIRONMENT);
        }
        let mut first = calls.remove(0);
        first.contents = delivered
            .iter()
            .filter_map(|(value, origin)| Some((value.clone(), infra[origin.0].put(origin.1)?)))
            .collect();
        first.delivery = Some(Delivery {
            choices,
            new_environment,
            departures,
            more: calls,
        });
        first
    }

    /// The fields of the operation that put each handle among `values`, as the dependencies hold them.
    fn contents_of<'v>(
        &self,
        infra: &[Box<dyn Instance>],
        routing: &infra::Routing,
        values: impl Iterator<Item = &'v Value>,
    ) -> Vec<(Value, Vec<(String, Val)>)> {
        values
            .filter_map(|v| Some((v.clone(), self.put_fields(infra, routing, v)?)))
            .collect()
    }

    /// The fields of the operation that put the thing `value` is a handle of, if it is one a dependency
    /// holds.
    fn put_fields(
        &self,
        infra: &[Box<dyn Instance>],
        routing: &infra::Routing,
        value: &Value,
    ) -> Option<Vec<(String, Val)>> {
        let Value::Handle(word, n) = value else {
            return None;
        };
        let n = u64::from(*n);
        (0..infra.len())
            .filter(|&d| self.handle_word(d) == word && routing.origin(d, n) == (d, n))
            .find_map(|d| infra[d].put(n))
    }

    /// Runs an action whose stimulus is an operation of a dependency, and waits until the service is done
    /// with the step (ADR 0038).
    fn run_operation(
        &self,
        ports: &mut Ports,
        model: &Model,
        call: &Call,
        action: &ActionDef,
        op: &check::OperationDef,
    ) -> Response {
        let env = Env {
            args: &call.args,
            bindings: &[],
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };
        // The bound on the first `expect` line is how long the service may take to be done with the step.
        let limit = rule(action, &env)
            .ok()
            .filter(|r| !r.within_reads_response)
            .and_then(|r| r.within.as_ref())
            .and_then(|d| positive(d, &env).ok())
            .unwrap_or(IO_TIMEOUT);
        let d = self.dependency_index(&op.dependency);
        if let Some(function) = call
            .delivery
            .as_ref()
            .and_then(|d| d.new_environment.as_ref())
            && let Some((f, _)) = ports.functions.get(function)
        {
            f.new_environment();
        }
        let infra = ports
            .infra
            .as_ref()
            .expect("a specification with dependencies runs with them");
        let start = Instant::now();
        // A function target's event is delivered by its platform, which invokes the function with it
        // (ADR 0047).
        let mut invoked = None;
        if let (Some(function), Some(delivery)) = (self.function_target(op), &call.delivery) {
            let (i, origin, payload) = infra.take_invocation(
                function,
                &mut Replay {
                    choices: &delivery.choices,
                    at: 0,
                },
            );
            let outcome = match ports.functions.get(function) {
                Some((f, _)) => f.invoke(payload.as_bytes()),
                None => pbt_lambda::Outcome::Failed(format!("`{function}` is not running")),
            };
            let response = match &outcome {
                pbt_lambda::Outcome::Response(b) | pbt_lambda::Outcome::Error(b) => {
                    String::from_utf8_lossy(b).into_owned()
                }
                _ => String::new(),
            };
            let ok = !outcome.is_error();
            infra
                .complete_invocation(function, i, ok, &response)
                .unwrap_or_else(|e| spec_error(&action.name, EvalError(e)));
            invoked = Some((origin, ok));
        }
        let performed = match &call.delivery {
            _ if invoked.is_some() => Ok(Performed::default()),
            None => {
                let no_state = self.outputs_state();
                let args_env = Env {
                    args: &call.args,
                    bindings: &[],
                    state: &no_state,
                    defs: &self.program.randoms,
                    members: None,
                };
                let args: Vec<(String, Val)> = op
                    .args
                    .iter()
                    .map(|(n, e)| {
                        let v = eval(e, &args_env).unwrap_or_else(|e| spec_error(&action.name, e));
                        (n.clone(), to_val(&v))
                    })
                    .collect();
                infra.perform(
                    d,
                    &op.operation,
                    &op.resource,
                    &args,
                    &mut Replay {
                        choices: &call.chosen,
                        at: 0,
                    },
                )
            }
            Some(delivery) => infra.perform(
                d,
                &op.operation,
                &op.resource,
                &[],
                &mut Replay {
                    choices: &delivery.choices,
                    at: 0,
                },
            ),
        }
        .unwrap_or_else(|r| spec_error(&action.name, refusal(r)));
        let routing = infra.routing();
        let binds: Vec<(String, Value)> = op
            .binds
            .iter()
            .zip(&performed.binds)
            .map(|(n, v)| (n.clone(), self.val_of(&routing, d, v)))
            .collect();
        let delivered: Vec<Value> = match invoked {
            Some(((od, n), _)) => vec![self.handle_of(&routing, od, n)],
            None => performed
                .delivered
                .iter()
                .map(|v| self.val_of(&routing, d, v))
                .collect(),
        };
        let mut fields = Ok(Vec::new());
        if let Some(delivery) = &call.delivery {
            let planned: Vec<Value> = std::iter::once(call)
                .chain(&delivery.more)
                .filter_map(|c| c.delivered.clone())
                .collect();
            if planned != delivered {
                let show = |vs: &[Value]| {
                    vs.iter()
                        .map(Value::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                fields = Err(NoResponse::Failed(format!(
                    "`{}` delivered {} where the step was drawn delivering {}: the imitation's state was not what the model kept",
                    op.dependency,
                    show(&delivered),
                    show(&planned)
                )));
            }
        }
        let mut step = self.infra_step(
            infra,
            start + limit,
            limit,
            binds,
            Some((d, op.operation.as_str(), &performed.delivered)),
        );
        if let Some((_, ok)) = invoked {
            step.results = vec![vec![("succeeded".to_string(), Value::Bool(ok))]];
        }
        if fields.is_ok()
            && let Some(first) = step.results.first()
        {
            fields = Ok(first.clone());
        }
        // What an operation that delivers nothing answers at once, such as a sign-in's tokens (ADR 0049).
        if call.delivery.is_none() && invoked.is_none() && !performed.results.is_empty() {
            let handle = self.handle_word(d);
            fields = Ok(performed
                .results
                .iter()
                .map(|(n, v)| (n.clone(), from_val(v, handle)))
                .collect());
        }
        let Ports {
            by_name, sessions, ..
        } = ports;
        wait_until_quiet(by_name, Instant::now() + IO_TIMEOUT);
        let elapsed = start.elapsed();
        // The step lasts until the bounds of its effect lines have passed (ADR 0053). Lines that read what
        // the operation bound are not known here, and wait only for the service.
        let (lines, defs) = match rule(action, &env) {
            Ok(r) => {
                let defs = effect_defs(action, r);
                (expand(&defs, &env).unwrap_or_default(), defs)
            }
            Err(_) => (Vec::new(), Vec::new()),
        };
        let (each, end) = deadlines(&defs, &lines, &env, start);
        let kinds = rule(action, &env).map_or(&[][..], |r| &r.bindings);
        let arrived = await_step(by_name, sessions, (&lines, &each, end), &env, kinds, start);
        let out_of_memory = killed(by_name);
        let thrashed = thrashed(by_name);
        Response {
            fields,
            elapsed,
            effects: arrived.effects,
            matched: arrived.matched,
            out_of_memory,
            thrashed,
            start,
            events: arrived.events,
            infra: Some(step),
            platform: Vec::new(),
        }
    }

    /// Waits until the service is done with the step, or `deadline` passes, and takes what happened to the
    /// dependencies: with `op`, the result fields of each thing operation `op` of dependency `d` delivered,
    /// by the dependency's own handles.
    fn infra_step(
        &self,
        infra: &Infra,
        deadline: Instant,
        limit: Duration,
        binds: Vec<(String, Value)>,
        op: Option<(usize, &str, &[Val])>,
    ) -> InfraStep {
        let settled = if infra.settle(deadline) {
            Ok(())
        } else {
            Err(limit)
        };
        let snapshot = infra.snapshot();
        let results = match op {
            Some((d, operation, delivered)) => {
                let handle = self.handle_word(d);
                delivered
                    .iter()
                    .map(|v| {
                        snapshot[d]
                            .results(operation, v)
                            .iter()
                            .map(|(n, v)| (n.clone(), from_val(v, handle)))
                            .collect()
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        InfraStep {
            snapshot,
            observed: infra.observations(),
            unsupported: infra.unsupported(),
            handshakes: infra.handshakes(),
            settled,
            binds,
            results,
            routing: infra.routing(),
            exchanges: Vec::new(),
        }
    }

    /// Every call the service made to a dependency during the step is one the specification expects, and
    /// every call it expects was made (ADR 0038). Each line matches exactly one call (ADR 0040). A call and
    /// its retries are one, but no imitation makes a call fail yet, so every call the service made counts.
    fn check_dependency_calls(
        &self,
        action: &str,
        expected: &[ExpectedCall],
        observed: &[(usize, &(usize, pbt_imitation::Observed))],
    ) -> Result<(), Violation> {
        let deps = &self.program.dependencies;
        let violation = |expected: String, observed: String| Violation {
            kind: Kind::Effect,
            check: action.to_string(),
            expected,
            observed,
        };
        let shown_calls = || {
            observed
                .iter()
                .map(|(_, (i, o))| show_call(&deps[*i].name, o, self.handle_word(*i)))
                .collect::<Vec<_>>()
                .join("; ")
        };
        let fits: Vec<Vec<bool>> = expected
            .iter()
            .map(|e| {
                observed
                    .iter()
                    .map(|(k, _)| e.fits.get(*k).copied().unwrap_or(false))
                    .collect()
            })
            .collect();
        let (line_of, call_of) = pairing(&fits, observed.len());
        for (k, (_, (i, o))) in observed.iter().enumerate() {
            let handle = self.handle_word(*i);
            if line_of[k].is_none() {
                let lines = expected
                    .iter()
                    .filter(|e| e.dependency == deps[*i].name)
                    .map(|e| e.shown.clone())
                    .collect::<Vec<_>>();
                let expected = if lines.is_empty() {
                    format!("no call to `{}`", deps[*i].name)
                } else {
                    format!("only {}", lines.join("; "))
                };
                return Err(violation(expected, show_call(&deps[*i].name, o, handle)));
            }
        }
        for (e, call) in expected.iter().zip(&call_of) {
            if call.is_none() {
                let calls = shown_calls();
                let observed = if calls.is_empty() {
                    format!("no call to `{}`", e.dependency)
                } else {
                    format!("only {calls}")
                };
                return Err(violation(e.shown.clone(), observed));
            }
        }
        Ok(())
    }
}

/// Pairs each line with one call it fits, and each call with at most one line, pairing as many as can be:
/// `fits[l][c]` says whether line `l` fits call `c`. Returns the line of each call and the call of each
/// line, where there is one.
#[allow(clippy::type_complexity)]
fn pairing(fits: &[Vec<bool>], calls: usize) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    fn augment(
        l: usize,
        fits: &[Vec<bool>],
        seen: &mut [bool],
        line_of: &mut [Option<usize>],
    ) -> bool {
        for c in 0..line_of.len() {
            if fits[l][c] && !seen[c] {
                seen[c] = true;
                if line_of[c].is_none_or(|other| augment(other, fits, seen, line_of)) {
                    line_of[c] = Some(l);
                    return true;
                }
            }
        }
        false
    }
    let mut line_of = vec![None; calls];
    for l in 0..fits.len() {
        augment(l, fits, &mut vec![false; calls], &mut line_of);
    }
    let mut call_of = vec![None; fits.len()];
    for (c, l) in line_of.iter().enumerate() {
        if let Some(l) = l {
            call_of[*l] = Some(c);
        }
    }
    (line_of, call_of)
}

/// Records that the state `name` now holds `v`. The members of a set or the keys of a map that it held
/// before keep their place; new ones follow in sorted order, as nothing else orders them.
fn enter(members: &mut BTreeMap<String, Vec<Value>>, name: &str, v: &Value) {
    let now: Vec<&Value> = match v {
        Value::Set(s) => s.iter().collect(),
        Value::Map(m) => m.keys().collect(),
        _ => {
            members.remove(name);
            return;
        }
    };
    let order = members.entry(name.to_string()).or_default();
    order.retain(|m| now.contains(&m));
    for m in now {
        if !order.contains(m) {
            order.push(m.clone());
        }
    }
}

/// One change to the state, with its values evaluated.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    Set(String, Value),
    /// A map's entry, set to a value or removed.
    Entry(String, Value, Option<Value>),
    /// A set's element, inserted or removed.
    Member(String, Value, bool),
}

impl Change {
    /// Why `other` contradicts this change, if it does: they state different things about the same part of
    /// the state in this test case.
    fn contradicts(&self, other: &Change) -> Option<String> {
        if self == other {
            return None;
        }
        let entry = |x: &str, k: &Value, v: &Option<Value>| match v {
            Some(v) => format!("`{x}[{k}]` becomes {v}"),
            None => format!("{k} is not in `{x}`"),
        };
        let member =
            |x: &str, k: &Value, b: bool| format!("{k} is {}in `{x}`", if b { "" } else { "not " });
        match (self, other) {
            (Change::Set(x, _), Change::Set(y, _)) if x == y => Some(format!(
                "two `afterwards` lines give `{x}` different values"
            )),
            (Change::Entry(x, k, v), Change::Entry(y, l, w)) if x == y && k == l => Some(format!(
                "the `afterwards` lines contradict each other in this test case: {} and {}",
                entry(x, k, v),
                entry(y, l, w)
            )),
            (Change::Member(x, k, a), Change::Member(y, l, b)) if x == y && k == l => {
                Some(format!(
                    "the `afterwards` lines contradict each other in this test case: {} and {}",
                    member(x, k, *a),
                    member(y, l, *b)
                ))
            }
            _ => None,
        }
    }

    /// Applies the change to `state`, and to `members`, the order in which the members of its sets and
    /// maps entered them.
    fn apply(
        self,
        state: &mut BTreeMap<String, Value>,
        members: &mut BTreeMap<String, Vec<Value>>,
    ) {
        match self {
            Change::Set(x, v) => {
                enter(members, &x, &v);
                state.insert(x, v);
            }
            Change::Entry(x, k, v) => {
                if let Some(Value::Map(m)) = state.get_mut(&x) {
                    let order = members.get_mut(&x).expect("a map has members");
                    match v {
                        Some(v) => {
                            if m.insert(k.clone(), v).is_none() {
                                order.push(k);
                            }
                        }
                        None => {
                            if m.remove(&k).is_some() {
                                order.retain(|m| *m != k);
                            }
                        }
                    }
                }
            }
            Change::Member(x, k, present) => {
                if let Some(Value::Set(s)) = state.get_mut(&x) {
                    let order = members.get_mut(&x).expect("a set has members");
                    if present {
                        if s.insert(k.clone()) {
                            order.push(k);
                        }
                    } else if s.remove(&k) {
                        order.retain(|m| *m != k);
                    }
                }
            }
        }
    }
}

/// The operation an action delivered to performs.
fn op_of(action: &ActionDef) -> &check::OperationDef {
    action
        .operation
        .as_ref()
        .expect("an action a dependency delivers to")
}

impl Spec {
    /// Records who put each thing the dependencies made during the step that is checked next, by action
    /// `action`: the specification, when its `do` line made it (`binds`), or the live service (ADR 0062).
    /// What a dependency made of a forward stands for what was first put, which is recorded already.
    fn record_puts(&self, model: &mut Model, action: &str, binds: &[(String, Value)]) {
        let step = model.step + 1;
        for (d, seen) in model.puts_seen.iter_mut().enumerate() {
            let mut n = *seen;
            while model.infra[d].put(n).is_some() {
                if model.routing.origin(d, n) == (d, n) {
                    let handle = self.handle_of(&model.routing, d, n);
                    let live = !binds.iter().any(|(_, v)| *v == handle);
                    model
                        .put_by
                        .entry(handle)
                        .or_insert((step, action.to_string(), live));
                }
                n += 1;
            }
            *seen = n;
        }
    }

    /// The violation for a thing delivered that no action takes (ADR 0062): the live service that put it
    /// broke what the consumer relies on, or, when the specification put it, the specification is wrong.
    fn untaken(
        &self,
        model: &Model,
        call: &Call,
        op: &check::OperationDef,
        check: String,
    ) -> Violation {
        let value = call.delivered.clone().expect("what was delivered");
        let takers: Vec<&str> = self
            .program
            .actions
            .iter()
            .filter(|a| {
                a.operation.as_ref().is_some_and(|o| {
                    o.delivers.is_some()
                        && o.dependency == op.dependency
                        && o.operation == op.operation
                        && o.resource == op.resource
                })
            })
            .map(|a| a.name.as_str())
            .collect();
        let what = self.shown_put(model, &value);
        let consumer = format!(
            "`{}.{}`'s consumers ({})",
            op.dependency,
            op.resource,
            takers
                .iter()
                .map(|t| format!("`{t}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        match model.put_by.get(&value) {
            Some((step, action, true)) => Violation {
                kind: Kind::Effect,
                check,
                expected: format!(
                    "what the service puts that reaches {consumer} is what one of them takes"
                ),
                observed: format!(
                    "{what}, put during step {step} (`{action}`), is taken by none of them"
                ),
            },
            Some((step, action, false)) => Violation {
                kind: Kind::Specification,
                check,
                expected: String::new(),
                observed: format!(
                    "{what}, put by `{action}` at step {step}, reaches {consumer}, and none of them takes it"
                ),
            },
            None => Violation {
                kind: Kind::Specification,
                check,
                expected: String::new(),
                observed: format!("{what} reaches {consumer}, and none of them takes it"),
            },
        }
    }

    /// A thing a dependency holds, with the fields of the operation that put it, for reports.
    fn shown_put(&self, model: &Model, value: &Value) -> String {
        let Value::Handle(word, n) = value else {
            return value.to_string();
        };
        let n = u64::from(*n);
        let fields = (0..model.infra.len())
            .filter(|&d| self.handle_word(d) == word && model.routing.origin(d, n) == (d, n))
            .find_map(|d| model.infra[d].put(n).map(|f| (d, f)));
        match fields {
            Some((d, fields)) => {
                let handle = self.handle_word(d);
                let shown: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{k} {}", from_val(v, handle)))
                    .collect();
                format!("{value} ({})", shown.join(", "))
            }
            None => value.to_string(),
        }
    }

    /// Checks a step's response, without what the platform did during it.
    fn check_step(
        &self,
        model: &mut Model,
        call: &Call,
        response: &Response,
    ) -> Result<(), Violation> {
        if call.owed.is_some() {
            return self.check_owed(model, call, response);
        }
        if call.imitated.is_some() {
            return self.check_imitated(model, call, response);
        }
        let Some(step) = &response.infra else {
            return self.check_one(
                model,
                call,
                response,
                &mut Vec::new(),
                &mut StepCalls::default(),
            );
        };
        let action = self.action(call);
        // What the dependencies hold is read as it is once the step has ended (ADR 0038).
        model.infra = step.snapshot.clone();
        model.routing = step.routing.clone();
        let mut step_calls = StepCalls {
            observed: step.observed.clone(),
            ..StepCalls::default()
        };
        // What a live service sent another is a call to the dependency that plays it, as the sender's
        // specification sees it, and an action of the receiver's specification (ADR 0063).
        let exchanges: Vec<Exchanged> = step.exchanges.iter().map(exchanged).collect();
        for x in &exchanges {
            step_calls.observed.push((x.dependency, x.observed.clone()));
        }
        let mut state = std::mem::take(&mut model.state);
        self.read_infra(&model.infra, &mut state);
        model.state = state;
        let deps = &self.program.dependencies;
        // What belongs to the whole step of a delivery, its end and the calls made during it, is named
        // after the delivery rather than after the action that handled what came first: shrinking may
        // change that, and the failure is the same (ADR 0038).
        let step_check = match (&action.operation, &call.delivery) {
            (Some(op), Some(_)) => format!("{} {} on {}", op.dependency, op.operation, op.resource),
            _ => action.name.clone(),
        };
        if let Some((i, why)) = step.handshakes.first() {
            let d = &deps[*i];
            return Err(Violation {
                kind: Kind::Imitation,
                check: format!("{} imitation", d.name),
                expected: format!(
                    "the service reaches `{}` at https://{}:{} over TLS, trusting the run's certificate authority, as the system's trust store and NODE_EXTRA_CA_CERTS give it (ADR 0049)",
                    d.name, d.host, d.port
                ),
                observed: format!("a TLS handshake failed: {why}"),
            });
        }
        // A mistake in a dependency's specification, found while imitating it, is not the service's
        // (ADR 0031).
        for (i, d) in deps.iter().enumerate() {
            if let Some(mistake) =
                spec_imitation(&*step.snapshot[i]).and_then(|s| s.mistakes.last())
            {
                return Err(Violation {
                    kind: Kind::Specification,
                    check: step_check,
                    expected: String::new(),
                    observed: format!("in `{}`'s specification: {mistake}", d.name),
                });
            }
        }
        if let Some((i, what)) = step.unsupported.first() {
            let d = &deps[*i];
            return Err(match &d.spec {
                // A request no action of the dependency's specification reads (ADR 0031).
                Some(spec) => Violation {
                    kind: Kind::Imitation,
                    check: format!("{} imitation", d.name),
                    expected: format!(
                        "the service sends `{}` requests that `{}` describes",
                        d.name, spec.file
                    ),
                    observed: format!("it sent {what}"),
                },
                None => Violation {
                    kind: Kind::Imitation,
                    check: format!("{} imitation", d.name),
                    expected: format!(
                        "the service uses `{}` within what the `{}` imitation implements",
                        d.name, d.imitation
                    ),
                    observed: format!("it sent {what}, which the imitation does not implement"),
                },
            });
        }
        // A call with arguments the dependency's specification does not hold (ADR 0031).
        for (i, o) in &step.observed {
            if let Some((_, pbt_imitation::Val::Text(why))) =
                o.fields.iter().find(|(n, _)| n == "outside")
            {
                return Err(Violation {
                    kind: Kind::Effect,
                    check: step_check,
                    expected: format!(
                        "the service uses `{}` within its specification",
                        deps[*i].name
                    ),
                    observed: format!("{}: {why}", show_spec_call(&deps[*i].name, o)),
                });
            }
        }
        if let Err(waited) = step.settled {
            let shown = value::duration(waited.as_millis() as i64);
            return Err(Violation {
                kind: Kind::Timeout,
                check: step_check,
                expected: format!("the service done with the step within {shown}"),
                observed: format!("it was not done within {shown}"),
            });
        }
        self.record_puts(model, &action.name, &step.binds);
        if let Some(sub) = std::iter::once(call)
            .chain(call.delivery.iter().flat_map(|d| &d.more))
            .find(|c| c.untaken)
        {
            return Err(self.untaken(model, sub, op_of(action), step_check));
        }
        let mut call = call.clone();
        call.args.extend(step.binds.iter().cloned());
        let more = call
            .delivery
            .as_ref()
            .map(|d| d.more.clone())
            .unwrap_or_default();
        // What a delivery's actions expect of the things delivered is named after the delivery too: a
        // consumer may handle what comes together as one, as Lambda's poller does a batch, so shrinking may
        // change which action sees the failure first (ADR 0043). Invariants keep their names.
        let delivered = call.delivery.is_some();
        let named = |sub: &Call, r: Result<(), Violation>| {
            r.map_err(|mut v| {
                if delivered && v.check == sub.action {
                    v.check = step_check.clone();
                }
                v
            })
        };
        // Each request a live service sent another is read back into the receiver's action, which is
        // checked after the step's own, against the receiver's model (ADR 0063).
        let mut observed_calls = Vec::new();
        for x in &exchanges {
            observed_calls.push(self.observed_call(&call, x, &step_check)?);
        }
        let mut expected = Vec::new();
        step_calls.more_to_come = !more.is_empty() || !observed_calls.is_empty();
        named(
            &call,
            self.check_one(model, &call, response, &mut expected, &mut step_calls),
        )?;
        // Several things delivered in one step are that many actions, in the order delivered, each seeing
        // the model as the one before left it.
        for (k, sub) in more.iter().enumerate() {
            step_calls.later = true;
            step_calls.more_to_come = k + 1 < more.len() || !observed_calls.is_empty();
            let sub_response = Response {
                fields: Ok(step.results.get(k + 1).cloned().unwrap_or_default()),
                effects: None,
                matched: Vec::new(),
                events: Vec::new(),
                infra: None,
                ..response.clone()
            };
            named(
                sub,
                self.check_one(model, sub, &sub_response, &mut expected, &mut step_calls),
            )?;
        }
        for (k, (sub, sub_response)) in observed_calls.iter().enumerate() {
            step_calls.later = true;
            step_calls.more_to_come = k + 1 < observed_calls.len();
            self.check_one(model, sub, sub_response, &mut expected, &mut step_calls)?;
        }
        // Every call to a dependency imitated from a specification is one a line took (ADR 0031).
        let untaken: Vec<String> = step_calls
            .observed
            .iter()
            .enumerate()
            .filter(|(k, (i, _))| deps[*i].spec.is_some() && !step_calls.claimed.contains(k))
            .map(|(_, (i, o))| show_spec_call(&deps[*i].name, o))
            .collect();
        if let Some(first) = untaken.first() {
            return Err(Violation {
                kind: Kind::Effect,
                check: step_check,
                expected: "no other call to a dependency".to_string(),
                observed: first.clone(),
            });
        }
        // The calls to the other dependencies, by their place among the step's calls.
        let others: Vec<(usize, &(usize, pbt_imitation::Observed))> = step
            .observed
            .iter()
            .enumerate()
            .filter(|(_, (i, _))| deps[*i].spec.is_none())
            .collect();
        self.check_dependency_calls(&step_check, &expected, &others)
    }
}

impl Spec {
    /// Runs the step of `call`: its request, its operation, or only its move of the clock.
    fn run_step(&self, ports: &mut Ports, model: &Model, call: &Call) -> Response {
        let action = self.action(call);
        if let Some(infra) = &ports.infra {
            infra.advance(call.now);
            // What the dependencies hold for others reaches it first, as it did when the step was drawn
            // (ADR 0047).
            infra
                .route(&mut Replay {
                    choices: &call.routing,
                    at: 0,
                })
                .unwrap_or_else(|e| spec_error(&action.name, EvalError(e)));
        }
        if let Some(op) = &action.operation {
            return self.run_operation(ports, model, call, action, op);
        }
        // An action without a request changes only the model's `now`, and the imitations' clocks with it.
        if action.request.is_none() && action.close.is_none() {
            let mut response = Response::without_request(ports.sessions.take());
            if let Some(infra) = &ports.infra {
                let env = Env {
                    args: &call.args,
                    bindings: &[],
                    state: &model.state,
                    defs: &self.program.randoms,
                    members: Some(&model.members),
                };
                for u in &action.updates {
                    if let Update::Set(x, e) = u
                        && x == NOW
                        && let Ok(Value::Time(t)) = eval(e, &env)
                    {
                        infra.advance(t);
                    }
                }
                let start = Instant::now();
                response.infra =
                    Some(self.infra_step(infra, start + IO_TIMEOUT, IO_TIMEOUT, Vec::new(), None));
            }
            return response;
        }
        // Requests are built from the arguments only, and the outputs of setups (ADR 0045); the checker
        // rejects state in a request.
        let no_state = self.outputs_state();
        let args_env = Env {
            args: &call.args,
            bindings: &[],
            state: &no_state,
            defs: &self.program.randoms,
            members: None,
        };

        // The rule that applies is known before the request is sent, and so is its bound, unless the bound
        // reads the response. The framework waits that long and no longer (ADR 0030); for an opening, that
        // long for the session to come into effect (ADR 0034). A mistake in the specification found here is
        // reported by `check`, which finds it again.
        let env = Env {
            args: &call.args,
            bindings: &[],
            state: &model.state,
            defs: &self.program.randoms,
            members: Some(&model.members),
        };
        // Rules that test what a call to a dependency answered are chosen once the call is known
        // (ADR 0031).
        let rule = if action.call_bindings.is_empty() {
            rule(action, &env).ok()
        } else {
            None
        };
        let bound_before = rule
            .filter(|r| !r.within_reads_response)
            .and_then(|r| r.within.as_ref())
            .and_then(|d| positive(d, &env).ok());
        // While request times are recorded, bounds are measured, not enforced, apart from an opening's,
        // which is how long the framework waits for it (ADR 0034).
        let opens = action.request.as_ref().is_some_and(|r| r.opens);
        let limit = bound_before
            .filter(|_| opens || !pbt_runtime::request_times::enabled())
            .unwrap_or(IO_TIMEOUT);

        let port = action
            .request
            .as_ref()
            .map_or(&self.program.port, |r| &r.port);
        let Ports {
            by_name,
            sessions,
            infra,
            ..
        } = ports;
        let cpu_before = cpu_usage(by_name, port);
        let mut start = Instant::now();
        let fields = match (&action.request, &action.close) {
            (_, Some(h)) if action.disconnects => {
                let handle = eval(h, &args_env).unwrap_or_else(|e| spec_error(&action.name, e));
                // Behind an imitation's entry point, the imitation deals with the end within the step, with
                // the choice drawn for it (ADR 0048).
                let behind = sessions
                    .port(&handle)
                    .and_then(|p| p.split_once('.'))
                    .filter(|_| infra.is_some())
                    .and_then(|(d, _)| self.program.dependencies.iter().position(|x| x.name == d))
                    .filter(|&d| {
                        self.is_entry_point(sessions.port(&handle).expect("a session's port"))
                            && declares_disconnect(&self.program.dependencies[d].imitation)
                    });
                match (behind, infra.as_ref()) {
                    (Some(d), Some(infra)) => {
                        infra.preset(d, pbt_imitation::DISCONNECT, call.disconnect);
                        let before = infra.sessions_ended(d);
                        if sessions.disconnect(&handle) {
                            infra.await_ended(d, before, Instant::now() + IO_TIMEOUT);
                        } else {
                            infra.clear_preset(d);
                        }
                    }
                    _ => {
                        sessions.disconnect(&handle);
                    }
                }
                Ok(Vec::new())
            }
            (_, Some(h)) => {
                let handle = eval(h, &args_env).unwrap_or_else(|e| spec_error(&action.name, e));
                sessions.close(&handle);
                Ok(Vec::new())
            }
            (Some(req), None) => {
                let args =
                    request_args(req, &args_env).unwrap_or_else(|e| spec_error(&action.name, e));
                // Every service has the one clock (ADR 0041).
                match set_clocks(by_name, call.now) {
                    Err(e) => Err(NoResponse::Failed(format!(
                        "the service's clock could not be set: {e}"
                    ))),
                    Ok(()) => match by_name.get_mut(port).expect("checked: a port").connect() {
                        Err(e) => Err(NoResponse::Failed(e.to_string())),
                        Ok(stream) if req.opens => {
                            start = Instant::now();
                            self.open(sessions, stream, req, &args, start + limit)
                        }
                        Ok(mut stream) => {
                            start = Instant::now();
                            exchange(
                                &mut *stream,
                                &req.protocol,
                                &args,
                                &self.program.settings,
                                start + limit,
                            )
                            .map_err(|e| {
                                if start.elapsed() >= limit {
                                    NoResponse::TimedOut(limit)
                                } else {
                                    NoResponse::Failed(e)
                                }
                            })
                        }
                    },
                }
            }
            (None, None) => unreachable!("an action with a request or a `close`"),
        };
        let elapsed = start.elapsed();
        let cpu_response = cpu_usage(by_name, port);
        // The services may still be at work between themselves (ADR 0041).
        wait_until_quiet(by_name, Instant::now() + IO_TIMEOUT);

        // The effect lines may be matched after the response, until the step ends. Their bounds, and what
        // they match, may read the response's bindings. A wrong response is reported before any effect, so
        // there is nothing to wait for then.
        let defs: Vec<&EffectDef> = rule.map(|r| effect_defs(action, r)).unwrap_or_default();
        let bound = match (rule, &fields) {
            (Some(r), Ok(f)) => {
                match match_fields(&r.fields, &r.bindings, f, self.fields_of(action), &env) {
                    Ok((true, _, bound)) => Some(bound),
                    _ => None,
                }
            }
            _ => None,
        };
        let (lines, defs) = match &bound {
            Some(b) => (expand(&defs, &env.with(b)).unwrap_or_default(), defs),
            None => (Vec::new(), Vec::new()),
        };
        let bound = bound.unwrap_or_default();
        let env = env.with(&bound);
        let (each, end) = deadlines(&defs, &lines, &env, start);
        let kinds = rule.map_or(&[][..], |r| &r.bindings);
        let arrived = await_step(by_name, sessions, (&lines, &each, end), &env, kinds, start);
        if pbt_runtime::request_times::enabled() {
            let cpu_step = cpu_usage(by_name, port);
            record_request_time(RequestTime {
                action,
                call,
                port,
                rule: rule.and_then(|r| action.rules.iter().position(|x| std::ptr::eq(x, r))),
                bound: bound_before,
                fields: &fields,
                elapsed,
                cpu: [cpu_before, cpu_response, cpu_step],
                effect_bounds: &each,
                matched: &arrived.matched,
                start,
            });
        }
        let out_of_memory = killed(by_name);
        let thrashed = thrashed(by_name);
        // The service may use its dependencies in answering (ADR 0038).
        let infra = infra.as_ref().map(|infra| {
            self.infra_step(
                infra,
                Instant::now() + IO_TIMEOUT,
                IO_TIMEOUT,
                Vec::new(),
                None,
            )
        });
        Response {
            fields,
            elapsed,
            effects: arrived.effects,
            matched: arrived.matched,
            out_of_memory,
            thrashed,
            start,
            events: arrived.events,
            infra,
            platform: Vec::new(),
        }
    }
}

/// The imitation of a dependency from its specification, if `instance` is one (ADR 0031).
fn spec_imitation(instance: &dyn Instance) -> Option<&SpecImitation> {
    instance.as_any()?.downcast_ref::<SpecImitation>()
}

/// Whether the imitation `name` declares the `disconnect` choice (ADR 0048).
fn declares_disconnect(name: &str) -> bool {
    crate::imitation::imitation(name).is_some_and(|i| {
        i.declaration()
            .choice_points
            .iter()
            .any(|c| c.name == pbt_imitation::DISCONNECT)
    })
}
