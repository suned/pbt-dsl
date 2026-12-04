//! Checks a parsed specification before anything runs, and turns it into a `Program` the interpreter runs.
//!
//! It resolves names, infers types (there are no type annotations), checks expectations against the
//! protocol's fields, checks the shape of each action, and translates `afterwards` postconditions into
//! updates (ADR 0012, "State after an action").

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::diag::Diagnostic;
use crate::format;
use crate::pattern;
use crate::protocol::{self, Declaration, FieldType, HeadPart, Place, Settings, Shape};
use crate::random::Alt;
use crate::syntax::*;
use crate::value::Value;

mod joined;
mod spec_dependency;

pub use joined::ImitatedConsumer;
pub(crate) use joined::{aws_name, settings_of};
pub use spec_dependency::SpecDef;
use spec_dependency::SpecInfo;

/// A checked specification.
#[derive(Debug, Clone)]
pub struct Program {
    /// Every service, in the order declared; several run together (ADR 0041).
    pub services: Vec<ServiceConfig>,
    /// The first service's port, `<service>.<port>`, for a step without a request of its own.
    pub port: String,
    pub states: Vec<(String, Expr)>,
    pub randoms: Vec<RandomDef>,
    pub actions: Vec<ActionDef>,
    pub invariants: Vec<InvariantDef>,
    /// Whether the specification uses `now`, and so needs the service's clock (ADR 0020).
    pub uses_time: bool,
    /// Whether the specification expects effects, and so needs them observed (ADR 0021).
    pub uses_effects: bool,
    /// Every destination an `expect http` or `expect connection` line names.
    pub destinations: Vec<Destination>,
    /// The settings of every protocol, as the `protocol` blocks give them or by default (ADR 0032).
    pub settings: BTreeMap<String, Settings>,
    /// The imitated dependencies (ADR 0038).
    pub dependencies: Vec<DependencyDef>,
    /// The dependencies run from their own images (ADR 0045).
    pub runs: Vec<RunDef>,
    /// The values its user gives, when the specification is imitated as a dependency (ADR 0031).
    pub setting_names: Vec<String>,
    /// The blocks after `eventually … from` lines, as actions (ADR 0052).
    pub reactions: Vec<ActionDef>,
    /// The consumers of the dependencies imitated from their specifications, which take what reaches
    /// their queues at step boundaries (ADR 0061).
    pub imitated_consumers: Vec<ImitatedConsumer>,
    /// The states of the dependencies its expressions read, each as `<dependency>.<name>`: the model reads
    /// only these of what the dependencies hold.
    pub dependency_reads: BTreeSet<String>,
}

/// A dependency run from its own image, in a VM of its own (ADR 0045).
#[derive(Debug, Clone, PartialEq)]
pub struct RunDef {
    /// What runs, as a service's block says it; it has no ports and no platform.
    pub config: ServiceConfig,
    /// Where the services reach it in a VM: the host name and the port after `run … at`.
    pub host: String,
    pub port: u16,
    /// Its setups, in order: a file's one, or each of the specifications' that share it (ADR 0063).
    pub setups: Vec<SetupDef>,
}

/// A dependency's `setup` block: a program run once, before any service starts (ADR 0045).
#[derive(Debug, Clone, PartialEq)]
pub struct SetupDef {
    /// What runs, as a service's block says it. Its `image` is empty for a setup that runs on the host.
    /// Its `ready_timeout` is how long it may take to finish.
    pub config: ServiceConfig,
    /// The names of the outputs it must write.
    pub outputs: Vec<String>,
}

impl SetupDef {
    /// Whether it runs on the host rather than in a VM of its own.
    pub fn on_host(&self) -> bool {
        self.config.image.is_empty()
    }
}

/// An imitated dependency, with its settings and resources checked against its imitation's declaration
/// (ADR 0038).
#[derive(Debug, Clone)]
pub struct DependencyDef {
    pub name: String,
    pub imitation: String,
    /// Where the service reaches it in a VM: the host name and the port after `imitate … at`.
    pub host: String,
    pub port: u16,
    /// Whether it is served over TLS, at an `https://` address (ADR 0049).
    pub tls: bool,
    /// Its settings, with the defaults for those not given.
    pub settings: Vec<(String, pbt_imitation::Val)>,
    pub resources: Vec<pbt_imitation::Resource>,
    /// For a dependency imitated from a specification, the specification (ADR 0031); `imitation` is then
    /// empty.
    pub spec: Option<std::sync::Arc<SpecDef>>,
    /// For a dependency imitated from a specification that the run runs live instead (ADR 0063), each of its
    /// ports reached over HTTP: the name this specification reaches it by, and the live service's port in
    /// the run, `<service>.<port>`.
    pub live: Option<Vec<(String, String)>>,
}

impl DependencyDef {
    /// Where the specification puts it.
    pub fn at(&self) -> pbt_imitation::At {
        pbt_imitation::At {
            host: self.host.clone(),
            port: self.port,
            secure: self.tls,
        }
    }
}

/// An operation of a dependency, as an action's stimulus (ADR 0038).
#[derive(Debug, Clone)]
pub struct OperationDef {
    pub dependency: String,
    pub imitation: String,
    pub operation: String,
    pub resource: String,
    /// The values of the head's slots and of the fields, by name, built from the arguments.
    pub args: Vec<(String, Expr)>,
    /// The names the head's `any` slots bind, in order, which the rest of the action reads as arguments.
    pub binds: Vec<String>,
    /// For an operation that delivers: what its actions take of what is delivered.
    pub delivers: Option<Delivers>,
}

/// What an action whose stimulus delivers takes (ADR 0038, 0062): a thing goes to the action whose argument
/// can be drawn as it, or whose patterns it meets.
#[derive(Debug, Clone, Default)]
pub struct Delivers {
    /// The argument that is what is delivered, and the state it is drawn from with `one of`.
    pub drawn: Option<(String, String)>,
    /// The name `any` gives what is delivered, in the line's slot.
    pub handle: Option<String>,
    /// Patterns on the fields of the operation that put what is delivered, by name, such as an event's
    /// `detail`.
    pub reads: Vec<(String, Expr)>,
    /// The names the patterns bind, in the order they bind them.
    pub binds: Vec<String>,
    /// The conditions after the patterns' `any`s, joined with `and` (ADR 0042).
    pub where_: Option<Expr>,
}

/// A destination the service may connect to (ADR 0021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// A host name or an IPv4 address.
    pub host: String,
    pub port: u16,
    /// Whether it is expected with `expect http`, rather than `expect connection`.
    pub http: bool,
}

/// Conditions on the model, checked after every action (ADR 0019).
#[derive(Debug, Clone)]
pub struct InvariantDef {
    pub name: String,
    pub conditions: Vec<Expr>,
}

/// How to set up and start the service (ADR 0013).
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceConfig {
    pub name: String,
    /// An image reference, by digest or by tag.
    pub image: String,
    /// Local directories added to the image: each directory, relative to the specification, and where it
    /// appears in the service's filesystem.
    pub layers: Vec<(String, String)>,
    pub workdir: Option<String>,
    pub command: Option<Vec<Template>>,
    pub env: Vec<(String, Template)>,
    pub ports: Vec<(String, u16)>,
    pub ready_timeout: std::time::Duration,
    /// The hard limit on the service's memory, in bytes (ADR 0030).
    pub memory_limit: Option<u64>,
    /// How the service runs on `lambda`, or `None` on `server` (ADR 0043).
    pub lambda: Option<LambdaConfig>,
}

/// A service on the `lambda` platform: an AWS Lambda function (ADR 0043).
#[derive(Debug, Clone, PartialEq)]
pub struct LambdaConfig {
    /// How long an invocation may take before it is stopped.
    pub timeout: std::time::Duration,
    pub handler: Option<String>,
    pub region: String,
    /// The name of the function's URL, if it has one.
    pub url: Option<String>,
    pub event_sources: Vec<EventSourceConfig>,
    /// Asynchronous invocation, as Lambda's event invoke configuration has it (ADR 0047): how many times a
    /// failed invocation is retried, how old an event may grow, and the dependency and queue an event that
    /// failed for good goes to.
    pub maximum_retry_attempts: u32,
    pub maximum_event_age: std::time::Duration,
    pub on_failure: Option<(String, String)>,
}

/// An SQS event source of a function (ADR 0043): the platform's poller reads a queue of an imitated
/// dependency and invokes the function with batches of its messages.
#[derive(Debug, Clone, PartialEq)]
pub struct EventSourceConfig {
    pub name: String,
    /// The dependency and its queue, as `<dependency>.<resource>` names them.
    pub dependency: String,
    pub queue: String,
    /// The most messages in one invocation.
    pub batch_size: u64,
    /// Whether the function reports the messages it could not apply (`ReportBatchItemFailures`).
    pub report_batch_item_failures: bool,
}

impl LambdaConfig {
    pub const DEFAULT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
    pub const DEFAULT_REGION: &str = "eu-west-1";
    pub const DEFAULT_RETRY_ATTEMPTS: u32 = 2;
    pub const DEFAULT_EVENT_AGE: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
}

/// A string in `command` or `env`, which may refer to ports by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Template(pub Vec<TemplatePart>);

#[derive(Debug, Clone, PartialEq)]
pub enum TemplatePart {
    Lit(String),
    /// One of the service's own ports, by name: the number it listens on.
    Port(String),
    /// The address the service reaches a dependency at, `<host>:<port>` (ADR 0038).
    Dependency(String),
    /// `{<service>.<port>}`: the address at which a port of a service is reached, `<host>:<port>`
    /// (ADR 0041).
    Address(String, String),
    /// `{<dependency>.<output>}`: an output of a dependency's setup (ADR 0045).
    Output(String, String),
}

/// What the names in `command` and `env` stand for: each of the service's ports' numbers, each
/// dependency's address (ADR 0038), and the address of each port of each service, by `<service>.<port>`
/// (ADR 0041).
#[derive(Debug, Clone, Default)]
pub struct Names {
    pub ports: BTreeMap<String, u16>,
    pub dependencies: BTreeMap<String, String>,
    pub addresses: BTreeMap<String, String>,
    /// Each output of a setup, by `<dependency>.<output>`, as it is written into a string: a text as it is,
    /// any other value as JSON (ADR 0045).
    pub outputs: BTreeMap<String, String>,
}

impl Template {
    /// The string with each port replaced by its number, and each dependency by its address.
    pub fn render(&self, names: &Names) -> String {
        self.0
            .iter()
            .map(|p| match p {
                TemplatePart::Lit(s) => s.clone(),
                TemplatePart::Port(name) => names.ports[name].to_string(),
                TemplatePart::Dependency(name) => names.dependencies[name].clone(),
                TemplatePart::Address(service, port) => {
                    names.addresses[&format!("{service}.{port}")].clone()
                }
                TemplatePart::Output(dependency, output) => {
                    names.outputs[&format!("{dependency}.{output}")].clone()
                }
            })
            .collect()
    }

    fn mentions_port(&self) -> bool {
        self.0.iter().any(|p| matches!(p, TemplatePart::Port(_)))
    }
}

impl ServiceConfig {
    /// Nothing set but the name, and the defaults.
    pub fn new(name: &str) -> Self {
        ServiceConfig {
            name: name.to_string(),
            image: String::new(),
            layers: Vec::new(),
            workdir: None,
            command: None,
            env: Vec::new(),
            ports: Vec::new(),
            ready_timeout: DEFAULT_READY_TIMEOUT,
            memory_limit: None,
            lambda: None,
        }
    }

    /// The name of the entry point requests reach the service at: its port, or its function URL
    /// (ADR 0043). One for now.
    pub fn entry_point(&self) -> Option<&str> {
        match &self.lambda {
            Some(l) => l.url.as_deref(),
            None => self.ports.first().map(|(p, _)| p.as_str()),
        }
    }

    /// The declared port numbers, by name.
    pub fn port_numbers(&self) -> BTreeMap<String, u16> {
        self.ports.iter().cloned().collect()
    }

    /// The command with the given port numbers and dependency addresses, if the specification sets one.
    pub fn command(&self, names: &Names) -> Option<Vec<String>> {
        self.command
            .as_ref()
            .map(|c| c.iter().map(|t| t.render(names)).collect())
    }

    /// The environment variables the specification sets, with the given port numbers and dependency
    /// addresses.
    pub fn env(&self, names: &Names) -> Vec<(String, String)> {
        self.env
            .iter()
            .map(|(n, t)| (n.clone(), t.render(names)))
            .collect()
    }

    /// Whether `command` or `env` refer to a port, so that the port number can be chosen at run time.
    pub fn mentions_ports(&self) -> bool {
        self.command.iter().flatten().any(Template::mentions_port)
            || self.env.iter().any(|(_, t)| t.mentions_port())
    }
}

#[derive(Debug, Clone)]
pub struct RandomDef {
    /// The definition's name; for generators written after an argument's `from`, `<action>.<argument>`.
    pub name: String,
    pub alts: Vec<Alt>,
}

#[derive(Debug, Clone)]
pub struct ActionDef {
    pub name: String,
    /// Where its name is in the specification, for reports (ADR 0056).
    pub span: Span,
    /// Each argument's name and the index of the `random` definition it is drawn from.
    pub params: Vec<(String, usize)>,
    /// `None` for an action that only sets `now` (ADR 0020), or that closes a subscription.
    pub request: Option<RequestDef>,
    /// The handle after `do <protocol> close`, for an action that ends a subscription from the client's side
    /// (ADR 0034, 0040), or after `do <protocol> disconnect`, which closes its connection (ADR 0048).
    pub close: Option<Expr>,
    /// Whether `close` disconnects, rather than ends the subscription first.
    pub disconnects: bool,
    /// The operation of an imitated dependency the action performs (ADR 0038).
    pub operation: Option<OperationDef>,
    pub rules: Vec<Rule>,
    pub updates: Vec<Update>,
    /// Effect lines outside the rules of an action with `when` rules, which apply whatever rule matched.
    /// They bind nothing, but for calls to a dependency imitated from a specification, which bind
    /// `call_bindings` for the rules (ADR 0031).
    pub effects: Vec<EffectDef>,
    pub call_bindings: Vec<String>,
    /// For the block after an `eventually … from` line, the action whose line it is (ADR 0052).
    pub reaction: Option<String>,
}

/// A request, checked against its protocol's declaration (ADR 0032).
#[derive(Debug, Clone)]
pub struct RequestDef {
    pub protocol: String,
    /// The head's words and values, by the names the protocol gives them.
    pub head: Vec<(String, HeadValue)>,
    /// The fields given, by name, with their types.
    pub fields: Vec<(String, FieldType, Expr)>,
    /// The fields sent as JSON: a JSON value as written, or an object or a list.
    pub json: Vec<String>,
    pub port: String,
    /// Whether the request opens a session, such as a subscription, rather than getting a response
    /// (ADR 0034).
    pub opens: bool,
}

#[derive(Debug, Clone)]
pub enum HeadValue {
    Word(String),
    Value(Expr, FieldType),
}

/// One expectation, with the condition that selects it (`None` for `otherwise` or a single `expect`).
#[derive(Debug, Clone)]
pub struct Rule {
    pub when: Option<Expr>,
    /// For a `when` rule, where its statement starts, at `when`, for reports that show the condition as
    /// written, before names given with `let` were expanded (ADR 0054, 0056).
    pub written: Option<Span>,
    pub fields: Vec<(String, Expr)>,
    /// The longest the request may take (ADR 0030).
    pub within: Option<Expr>,
    /// Whether `within` reads a value bound from the response, and so is known only once it is read.
    pub within_reads_response: bool,
    pub where_: Option<Expr>,
    /// The names `any` binds in the fields' patterns, and the kind of value each must be.
    pub bindings: Vec<(String, Scalar)>,
    /// The `afterwards` lines of the rule's block, which apply only when the rule matched.
    pub updates: Vec<Update>,
    /// The rule's effect lines (ADR 0021). Their bindings follow the response's in `bindings`.
    pub effects: Vec<EffectDef>,
    /// How many of `bindings` the response's patterns bind; the rest are bound by effect lines.
    pub response_bindings: usize,
    /// The rules of one `when`, `otherwise` or `expect response` that are alternative outcomes,
    /// `{ … } or { … }`, share a group, in order (ADR 0031).
    pub group: usize,
    /// What `any` names in the targets of the `afterwards` lines, which the imitation picks, in order
    /// (ADR 0031).
    pub picks: Vec<Pick>,
}

/// A value a dependency imitated from its specification picks that is not in its response, named with
/// `any` in the target of an `afterwards` line, with the condition after `where` (ADR 0031).
#[derive(Debug, Clone)]
pub struct Pick {
    pub name: String,
    pub condition: Option<Expr>,
}

/// An effect line, checked (ADR 0021).
#[derive(Debug, Clone)]
pub struct EffectDef {
    pub kind: EffectDefKind,
    /// How soon after the start of the request the effect happens (ADR 0030). It reads the arguments, the
    /// state and the response's bindings, never its own line's.
    pub within: Option<Expr>,
    pub where_: Option<Expr>,
    /// `for each <name> in <collection> [where <condition>]`: the line stands for one line for each element
    /// that meets the condition, with the element as `name` (ADR 0034).
    pub each: Option<EachDef>,
    /// Whether the line is `eventually`: what it matches may come after later steps, and must have come
    /// by the time the test case has settled (ADR 0052).
    pub eventually: bool,
    /// For a line `from` a dependency with a block, the block, by its index in `Program::reactions`.
    pub block: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct EachDef {
    pub name: String,
    pub collection: Expr,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone)]
pub enum EffectDefKind {
    File {
        change: pbt_runner::FileChange,
        path: PathPattern,
        contents: Option<Expr>,
    },
    /// A request the service sent to a written-out destination; or, with `from`, one a dependency imitated
    /// from a specification owes the service, to `destination`, a port written `<service>.<port>`
    /// (ADR 0052).
    Http {
        method: String,
        path: PathPattern,
        destination: String,
        from: Option<String>,
        headers: Option<Expr>,
        body: Option<Expr>,
    },
    /// A request the service sent to a dependency imitated from a specification, to its port, and the
    /// patterns after `answered with` for what it got back (ADR 0031).
    Call {
        dependency: String,
        /// The port it is to, as the user's specification names it (ADR 0061).
        entry: String,
        method: String,
        path: PathPattern,
        headers: Option<Expr>,
        body: Option<Expr>,
        answered: Vec<(String, Expr)>,
    },
    /// In a dependency's specification: a request the dependency sends to a URL, with the values it sends
    /// (ADR 0031, 0052).
    Send {
        method: String,
        url: Expr,
        headers: Option<Expr>,
        body: Option<Expr>,
    },
    Connection {
        destination: String,
        contents: Option<Expr>,
    },
    /// An event on an open subscription, or its end by the service (ADR 0034), with the fields to match,
    /// those left out with the value their protocol declares.
    Event {
        handle: Expr,
        end: bool,
        fields: Vec<(String, Expr)>,
    },
    /// What the service did to an imitated dependency (ADR 0038): an observation on a resource, with the
    /// head's slots and the fields to match, by name. A field left out is not checked.
    Dependency {
        dependency: String,
        observation: String,
        resource: Option<String>,
        fields: Vec<(String, Expr)>,
        /// The parts of the head that name what the call created with `new`, and the names (ADR 0047).
        binds: Vec<(String, String)>,
    },
}

/// A path to match: text, values inserted with `{…}`, names bound with `{any …}`, which match within one
/// segment, and with `rest`, anything below (a final `/...`).
#[derive(Debug, Clone)]
pub struct PathPattern {
    pub parts: Vec<StrPart>,
    pub rest: bool,
}

/// The kind of value a binding takes from a response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    Text,
    Integer,
    Bool,
    /// Its uses do not fix a kind, so any of the above.
    Any,
}

/// The update an `afterwards` postcondition determines.
#[derive(Debug, Clone)]
pub enum Update {
    /// `x becomes e`
    Set(String, Expr),
    /// `x[k] becomes e`
    Put(String, Expr, Expr),
    /// `x[k]["<field>"]… becomes e`: a field below a map's entry (ADR 0028).
    PutField(String, Expr, Vec<String>, Expr),
    /// `k not in x`, for a map or a set
    Remove(String, Expr),
    /// `k in s`, for a set
    Insert(String, Expr),
    /// An update for each element of a collection, with the element as `name` (ADR 0038).
    Each(EachDef, Box<Update>),
}

/// How long a service may take to accept connections when `ready_timeout` is not set (ADR 0013).
pub const DEFAULT_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Checks a specification. Files that settings name are read relative to `base` (ADR 0032).
pub fn check(file: &File, base: &Path) -> Result<Program, Vec<Diagnostic>> {
    check_together(file, base, BTreeMap::new())
}

/// Checks the specifications a run names, merged into one (ADR 0063). `live` gives each dependency imitated
/// from one of them, by its name in the merged file, and the prefix of that specification's names.
pub(crate) fn check_together(
    file: &File,
    base: &Path,
    live: BTreeMap<String, String>,
) -> Result<Program, Vec<Diagnostic>> {
    let mut c = Checker {
        base: base.to_path_buf(),
        live_specs: live,
        ..Checker::default()
    };
    let program = c.file(file);
    if c.errors.is_empty() {
        Ok(program)
    } else {
        c.errors.sort_by_key(|d| d.span.start);
        Err(c.errors)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Ty {
    Text,
    Num,
    Bool,
    Duration,
    Time,
    Map(Box<Ty>, Box<Ty>),
    Set(Box<Ty>),
    /// An object, by its index in `Checker::records`, whose fields are known as far as checked so far.
    Record(usize),
    List(Box<Ty>),
    /// An open session, such as a subscription (ADR 0034).
    Handle,
    Var(usize),
}

/// The fields of an object type, or the object type it was merged into.
#[derive(Debug, Clone)]
enum RecordSlot {
    Fields(BTreeMap<String, Ty>),
    Link(usize),
}

#[derive(Default)]
struct Checker {
    errors: Vec<Diagnostic>,
    vars: Vec<Option<Ty>>,
    records: Vec<RecordSlot>,
    /// Object generators with `...<random>`: their object type and the definition they copy.
    spreads: Vec<(usize, usize, Span)>,
    /// Names of `random` definitions that `in` or `invalid` use, which must not depend on the test case.
    static_uses: Vec<(usize, Span, &'static str)>,
    /// Lists with `unique by`: the element's type, the field, and where.
    unique_fields: Vec<(Ty, String, Span)>,
    /// Each action's request body type, with the field, to decide after checking whether it is sent as JSON.
    body_types: Vec<(String, String, Ty)>,
    /// Where files that settings name are, relative to.
    base: PathBuf,
    /// The settings each `protocol` block gives, with the defaults, and where each value is written.
    settings: BTreeMap<String, Settings>,
    setting_spans: BTreeMap<(String, String), Span>,
    states: BTreeMap<String, Ty>,
    randoms: BTreeMap<String, usize>,
    /// The type each `random` definition draws, by index.
    random_types: Vec<Ty>,
    /// The `random` definitions with an alternative that failed to check.
    incomplete_randoms: std::collections::BTreeSet<usize>,
    /// Each `service` block's name and the names of its ports, which a request names together (ADR 0040,
    /// 0041).
    services: Vec<(String, Vec<String>)>,
    /// The services on `lambda`, whose entry point is a function URL rather than a port (ADR 0043).
    functions: Vec<String>,
    /// The service whose block is being checked, by index in `services`, whose ports `{…}` names alone.
    current_service: Option<usize>,
    /// The bindings used since the start of the current rule.
    used: std::collections::BTreeSet<String>,
    /// Bindings whose kind is known only once the whole file is checked.
    pending: Vec<PendingBinding>,
    /// Checks that wait until the types they need are known: arithmetic, comparisons, and values sent or
    /// matched on the wire.
    deferred: Vec<Deferred>,
    /// The `random` definitions written after an argument's `from`, by action and argument.
    inline_randoms: BTreeMap<(String, String), usize>,
    /// Whether `now` is used.
    uses_time: bool,
    /// Where a conversion was reported, so that the arithmetic around it is not reported as well.
    failed_as: Vec<Span>,
    /// Whether an effect line was checked.
    uses_effects: bool,
    /// The destinations effect lines name, and where.
    destinations: Vec<(Destination, Span)>,
    /// The protocols of the specification's requests that can open sessions (ADR 0034), whose event fields
    /// event lines have.
    session_protocols: Vec<String>,
    /// Whether a request opens a session, and the shapes of each opening's event fields.
    session_shapes: Vec<Vec<(String, Shape)>>,
    /// Event lines' patterns of fields whose shape the opening determines, checked once every opening is
    /// known; and where the first event line is.
    event_patterns: Vec<(String, Expr)>,
    first_event_line: Option<Span>,
    /// The imitated dependencies, checked (ADR 0038).
    dependencies: Vec<DependencyDef>,
    /// The names of every `dependency` block, checked or not.
    dependency_names: Vec<String>,
    /// The dependencies run from their own images, checked (ADR 0045).
    runs: Vec<RunDef>,
    /// The outputs each run dependency's setup declares, by dependency, checked or not.
    outputs: BTreeMap<String, Vec<String>>,
    /// The names of the dependencies run from their own images, checked or not.
    run_names: Vec<String>,
    /// The entry points of each imitated dependency, resources whose kind is one (ADR 0048), checked or
    /// not: what request lines and `{<dependency>.<resource>}` may name.
    entry_points: BTreeMap<String, Vec<String>>,
    /// The type of each output read in an expression, by `<dependency>.<output>`: whatever JSON value the
    /// setup writes, one type for every use.
    output_types: BTreeMap<String, Ty>,
    /// Settings that name a resource of another dependency or a function (ADR 0047), checked once every
    /// dependency and service is known: what they must be, the value, and where.
    references: Vec<(pbt_imitation::Type, String, Span)>,
    /// Values ranged over or tested with `in` before their kind of collection was known, with the type of
    /// their keys or elements.
    collections: Vec<(Ty, Ty)>,
    /// Whether this specification is checked as one a dependency is imitated from (ADR 0031).
    as_dependency: bool,
    /// In a run of several specifications, each dependency imitated from one of them, which runs live, and
    /// the prefix of that specification's names in the run (ADR 0063).
    live_specs: BTreeMap<String, String>,
    /// Whether a service has no image, so that the specification can only be imitated (ADR 0031).
    imitated_only: bool,
    /// The `setting` lines of the service (ADR 0031).
    setting_names: Vec<String>,
    /// The dependencies imitated from a specification, by name (ADR 0031).
    spec_deps: BTreeMap<String, SpecInfo>,
    /// The states of the dependencies an expression reads, as `<dependency>.<name>`.
    dependency_reads: BTreeSet<String>,
    /// The consumers of the dependencies imitated from their specifications (ADR 0061).
    imitated_consumers: Vec<ImitatedConsumer>,
    /// Their `random` definitions, which come first in the user's own.
    imported_randoms: Vec<RandomDef>,
    /// The ports their settings name, checked once the services are known.
    setting_ports: Vec<(String, String, Span)>,
    /// Whether an `eventually` line is being checked (ADR 0052).
    owing: bool,
    /// The action being checked, by name.
    current_action: String,
    /// The names a reaction's block sees as arguments, for the next `action` (ADR 0052).
    extra_params: Option<BTreeMap<String, Ty>>,
    /// The blocks after `eventually … from` lines, checked as actions (ADR 0052).
    reactions: Vec<ActionDef>,
    /// The test case's choices while a step runs, which every dependency imitated from a specification
    /// draws from (ADR 0031).
    live: std::sync::Arc<std::sync::Mutex<Option<pbt_runtime::Choices>>>,
}

/// A check that waits until the types it needs are known.
enum Deferred {
    /// `l + r`, `l - r` or `l * r`, of type `res`. Integers, durations and times combine as `ARITHMETIC`
    /// says.
    Arith {
        op: BinOp,
        l: Ty,
        r: Ty,
        res: Ty,
        span: Span,
        operands: (Span, Span),
    },
    /// A value that must be an integer, a duration or a time: compared with `<`, or negated.
    Ordered { ty: Ty, negated: bool, span: Span },
    /// A value sent or matched on the wire, which cannot be a time or a duration without a conversion, nor a handle.
    Wire { ty: Ty, expr: Expr },
    /// A response's body compared with a value: text, an object or a list.
    Body { ty: Ty, span: Span },
}

/// How `+`, `-` and `*` combine integers (N), durations (D) and times (T): the left operand, the right
/// operand and the result (ADR 0020, 0030).
const ARITHMETIC: &[(BinOp, [Arith; 3])] = &[
    (BinOp::Add, [Arith::N, Arith::N, Arith::N]),
    (BinOp::Add, [Arith::D, Arith::D, Arith::D]),
    (BinOp::Add, [Arith::T, Arith::D, Arith::T]),
    (BinOp::Add, [Arith::D, Arith::T, Arith::T]),
    (BinOp::Sub, [Arith::N, Arith::N, Arith::N]),
    (BinOp::Sub, [Arith::D, Arith::D, Arith::D]),
    (BinOp::Sub, [Arith::T, Arith::D, Arith::T]),
    (BinOp::Sub, [Arith::T, Arith::T, Arith::D]),
    (BinOp::Mul, [Arith::N, Arith::N, Arith::N]),
    (BinOp::Mul, [Arith::D, Arith::N, Arith::D]),
    (BinOp::Mul, [Arith::N, Arith::D, Arith::D]),
];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Arith {
    N,
    D,
    T,
}

impl Arith {
    fn ty(self) -> Ty {
        match self {
            Arith::N => Ty::Num,
            Arith::D => Ty::Duration,
            Arith::T => Ty::Time,
        }
    }
}

struct PendingBinding {
    action: String,
    rule: usize,
    binding: usize,
    ty: Ty,
    span: Span,
}

/// A rule as written: its condition, its `expect` line, its effect lines, and the `afterwards` lines of its
/// block.
struct RuleSource<'a> {
    when: Option<&'a Expr>,
    /// For a `when` rule, its line from `when` on, for reports (ADR 0056).
    written: Option<Span>,
    expect: &'a Expect,
    effects: Vec<&'a Effect>,
    posts: Vec<(&'a Post, Span)>,
    /// The alternatives of one rule share a group (ADR 0031).
    group: usize,
}

/// The generators written after an argument's `from`, unless they are just the name of a `random`
/// definition.
/// The `port` resources of a service's `server` platform (ADR 0043). Those of any other platform are taken
/// as well, so that a platform that has no ports is reported and the ports' uses are not.
fn port_resources(entries: &[ServiceEntry]) -> impl Iterator<Item = &ResourceBlock> {
    entries
        .iter()
        .filter_map(|e| match &e.kind {
            EntryKind::Platform(p) => Some(&p.entries),
            _ => None,
        })
        .flatten()
        .filter_map(|entry| match entry {
            BlockEntry::Resource(r) if r.kind.name == "port" => Some(r),
            _ => None,
        })
}

/// The `url` resources of a service's `lambda` platform: its function URL (ADR 0043).
fn url_resources(entries: &[ServiceEntry]) -> impl Iterator<Item = &ResourceBlock> {
    entries
        .iter()
        .filter_map(|e| match &e.kind {
            EntryKind::Platform(p) if p.name.name == "lambda" => Some(&p.entries),
            _ => None,
        })
        .flatten()
        .filter_map(|entry| match entry {
            BlockEntry::Resource(r) if r.kind.name == "url" => Some(r),
            _ => None,
        })
}

fn inline(p: &Param) -> Option<&[Source]> {
    match p.from.as_slice() {
        [
            Source {
                kind: SourceKind::Ref(_),
                ..
            },
        ] => None,
        sources => Some(sources),
    }
}

/// A protocol's settings, with the defaults for those `values` does not give.
/// The plural of a kind of resource, for messages: `queues`, `buses`.
fn plural(kind: &str) -> String {
    if kind.ends_with('s') {
        format!("{kind}es")
    } else {
        format!("{kind}s")
    }
}

/// A JSON value written out in a setting, such as an EventBridge rule's pattern (ADR 0047): text, numbers,
/// booleans, `null`, lists and objects, without names or interpolation.
fn literal_json(e: &Expr) -> Option<pbt_imitation::Val> {
    use pbt_imitation::Val;
    Some(match &e.kind {
        ExprKind::Str(parts) => match parts.as_slice() {
            [] => Val::Text(String::new()),
            [StrPart::Lit(s)] => Val::Text(s.clone()),
            _ => return None,
        },
        ExprKind::Raw { text, .. } => Val::Text(text.clone()),
        ExprKind::Num(n) => Val::Int(*n),
        ExprKind::Neg(inner) => match &inner.kind {
            ExprKind::Num(n) => Val::Int(-*n),
            _ => return None,
        },
        ExprKind::Bool(b) => Val::Bool(*b),
        ExprKind::Null => Val::Null,
        ExprKind::List { items, rest: false } => {
            Val::List(items.iter().map(literal_json).collect::<Option<_>>()?)
        }
        ExprKind::Object {
            spread: None,
            fields,
            rest: false,
        } => Val::Object(
            fields
                .iter()
                .map(|f| Some((f.key.clone(), literal_json(&f.value)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

fn with_defaults(decl: &Declaration, mut values: BTreeMap<String, String>) -> Settings {
    for s in &decl.settings {
        if let Some(d) = &s.default {
            values.entry(s.name.clone()).or_insert_with(|| d.clone());
        }
    }
    Settings(values)
}

/// A JSON value as a pattern, for the value a field has when an `expect` line leaves it out.
fn json_expr(v: &serde_json::Value) -> Expr {
    use serde_json::Value as J;
    let kind = match v {
        J::Null => ExprKind::Null,
        J::Bool(b) => ExprKind::Bool(*b),
        J::Number(n) => ExprKind::Num(n.as_i64().unwrap_or_default()),
        J::String(s) => ExprKind::Str(vec![StrPart::Lit(s.clone())]),
        J::Array(items) => ExprKind::List {
            items: items.iter().map(json_expr).collect(),
            rest: false,
        },
        J::Object(fields) => ExprKind::Object {
            spread: None,
            fields: fields
                .iter()
                .map(|(k, v)| Field {
                    key: k.clone(),
                    key_span: 0..0,
                    value: json_expr(v),
                })
                .collect(),
            rest: false,
        },
    };
    Expr { kind, span: 0..0 }
}

/// Where a range of bytes of a constant's text is in the source: in a `"""…"""` literal, through the
/// lines it was taken from; in a string, from its opening quote.
fn constant_span(e: &Expr, at: std::ops::Range<usize>) -> Span {
    match &e.kind {
        ExprKind::Raw { text, lines } => {
            let place = |offset: usize| {
                let mut start = 0;
                for (i, line) in text.split('\n').enumerate() {
                    let end = start + line.len();
                    if offset <= end {
                        return lines[i] + (offset - start);
                    }
                    start = end + 1;
                }
                lines.last().copied().unwrap_or(e.span.start)
            };
            let (start, end) = (place(at.start), place(at.end));
            start..end.max(start + 1)
        }
        _ => e.span.start + 1 + at.start..e.span.start + 1 + at.end.max(at.start + 1),
    }
}

/// Whether an alternative can produce a value, given which definitions can.
fn alt_produces(a: &Alt, produces: &[bool]) -> bool {
    match a {
        Alt::Earlier(j) | Alt::Ref(j) | Alt::Invalid(j) => produces[*j],
        Alt::Object { fields, .. } => fields
            .iter()
            .all(|(_, alts)| alts.iter().any(|a| alt_produces(a, produces))),
        Alt::List { element, lo, .. } => *lo == 0 || alt_produces(element, produces),
        _ => true,
    }
}

/// The fields of an operation's result, as a protocol declares a response's, for its `expect` lines
/// (ADR 0038).
fn operation_declaration(op: &OperationDef) -> Declaration {
    let results = crate::imitation::imitation(&op.imitation)
        .and_then(|i| i.declaration().operation(&op.operation))
        .map(|o| o.results.as_slice())
        .unwrap_or_default();
    Declaration {
        name: format!("{} {}", op.imitation, op.operation),
        head: Vec::new(),
        request_fields: Vec::new(),
        response_fields: results
            .iter()
            .map(|f| protocol::ResponseField {
                name: f.name.to_string(),
                ty: crate::imitation::field_type(f.ty),
                left_out: None,
            })
            .collect(),
        settings: Vec::new(),
        beneath: None,
        session: None,
    }
}

const ANY_ONLY_IN_PATTERNS: &str =
    "`any` can only be used in a response's `body` pattern, such as `body {\"id\": any id}`";

const NEW_ONLY_FOR_HANDLES: &str = "`new` names what a step creates, where it creates it, such as the message in `do sqs send new m to sqs.orders` or the subscription in `expect response with subscription new s`; a value matched is named with `any` (ADR 0040)";

/// Whether an expression is a JSON object or array, as a request's body or a response pattern.
fn is_json(e: &Expr) -> bool {
    matches!(e.kind, ExprKind::Object { .. } | ExprKind::List { .. })
}

/// Whether an expression is a string that binds a value with `{any name}`: a text pattern.
/// The lines of each alternative a block's lines stand for: a line `{ … } or { … }` among them stands for
/// each of its blocks in turn, in order, so the first alternative is made of the first blocks (ADR 0031).
fn flatten(stmts: &[Stmt]) -> Vec<Vec<&Stmt>> {
    let mut out: Vec<Vec<&Stmt>> = vec![Vec::new()];
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Alternatives(blocks) => {
                let mut next = Vec::new();
                for prefix in &out {
                    for b in blocks {
                        for tail in flatten(&b.stmts) {
                            let mut lines = prefix.clone();
                            lines.extend(tail);
                            next.push(lines);
                        }
                    }
                }
                out = next;
            }
            _ => out.iter_mut().for_each(|lines| lines.push(stmt)),
        }
    }
    out
}

pub(crate) fn binds_in_text(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Str(parts) if parts.iter().any(|p| matches!(p, StrPart::Interp(x) if matches!(x.kind, ExprKind::Any(..)))))
}

/// The conditions after the `any`s in pattern `e`, in order (ADR 0042).
fn any_conditions(e: &Expr, out: &mut Vec<Expr>) {
    match &e.kind {
        ExprKind::Any(_, Some(c)) => out.push((**c).clone()),
        ExprKind::Object { fields, .. } => {
            fields.iter().for_each(|f| any_conditions(&f.value, out));
        }
        ExprKind::List { items, .. } => items.iter().for_each(|x| any_conditions(x, out)),
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Interp(x) = p {
                    any_conditions(x, out);
                }
            }
        }
        _ => {}
    }
}

/// Whether `e` reads any of `names`.
fn mentions(e: &Expr, names: &BTreeMap<String, Ty>) -> bool {
    let sub = |x: &Expr| mentions(x, names);
    match &e.kind {
        ExprKind::Name(n) => names.contains_key(n),
        ExprKind::Neg(x)
        | ExprKind::Count(x)
        | ExprKind::Not(x)
        | ExprKind::Convert(x, _)
        | ExprKind::Json(x) => sub(x),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::HmacSha256(a, b) => {
            sub(a) || sub(b)
        }
        ExprKind::All(b) | ExprKind::Sum(b) | ExprKind::Each(b) => {
            sub(&b.collection) || sub(&b.body) || b.filter.as_ref().is_some_and(sub)
        }
        ExprKind::Str(parts) => parts
            .iter()
            .any(|p| matches!(p, StrPart::Interp(x) if sub(x))),
        ExprKind::List { items, .. } => items.iter().any(sub),
        ExprKind::Object { fields, .. } => fields.iter().any(|f| sub(&f.value)),
        _ => false,
    }
}

/// What names an expression may use.
struct Scope<'a> {
    params: &'a BTreeMap<String, Ty>,
    /// The names a rule's response pattern binds, where they can be used.
    bindings: Option<&'a BTreeMap<String, Ty>>,
    states: bool,
    /// Why state cannot be used here, when it cannot.
    context: &'a str,
}

impl Checker {
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.errors.push(Diagnostic::new(span, message));
    }

    fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        Ty::Var(self.vars.len() - 1)
    }

    fn resolve(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Var(v) => match &self.vars[*v] {
                Some(t) => self.resolve(t),
                None => ty.clone(),
            },
            Ty::Map(k, v) => Ty::Map(Box::new(self.resolve(k)), Box::new(self.resolve(v))),
            Ty::Set(e) => Ty::Set(Box::new(self.resolve(e))),
            Ty::List(e) => Ty::List(Box::new(self.resolve(e))),
            Ty::Record(r) => Ty::Record(self.find(*r)),
            _ => ty.clone(),
        }
    }

    /// The object type `r` was merged into.
    fn find(&self, r: usize) -> usize {
        match &self.records[r] {
            RecordSlot::Link(to) => self.find(*to),
            RecordSlot::Fields(_) => r,
        }
    }

    fn new_record(&mut self, fields: BTreeMap<String, Ty>) -> Ty {
        self.records.push(RecordSlot::Fields(fields));
        Ty::Record(self.records.len() - 1)
    }

    fn fields_of(&self, r: usize) -> BTreeMap<String, Ty> {
        match &self.records[self.find(r)] {
            RecordSlot::Fields(f) => f.clone(),
            RecordSlot::Link(_) => unreachable!("found"),
        }
    }

    /// The type of the field `key` of the object type `r`. Object types are open: a field not seen yet is
    /// added, and reading a field an object does not have is a mistake found when it runs.
    fn field(&mut self, r: usize, key: &str) -> Ty {
        let r = self.find(r);
        if let RecordSlot::Fields(f) = &self.records[r]
            && let Some(t) = f.get(key)
        {
            return t.clone();
        }
        let t = self.fresh();
        if let RecordSlot::Fields(f) = &mut self.records[r] {
            f.insert(key.to_string(), t.clone());
        }
        t
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.resolve(a), self.resolve(b));
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), other) | (other, Ty::Var(x)) => {
                self.vars[*x] = Some(other.clone());
                true
            }
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => self.unify(k1, k2) && self.unify(v1, v2),
            (Ty::Set(e1), Ty::Set(e2)) => self.unify(e1, e2),
            (Ty::List(e1), Ty::List(e2)) => self.unify(e1, e2),
            (Ty::Record(x), Ty::Record(y)) if x == y => true,
            (Ty::Record(x), Ty::Record(y)) => {
                // Two object types are one: the fields of both, each field's types unified.
                let (x, y) = (*x, *y);
                let theirs = self.fields_of(y);
                self.records[y] = RecordSlot::Link(x);
                let mut ok = true;
                for (k, t) in theirs {
                    let mine = self.field(x, &k);
                    ok &= self.unify(&mine, &t);
                }
                ok
            }
            _ => a == b,
        }
    }

    fn describe(&self, ty: &Ty) -> String {
        match self.resolve(ty) {
            Ty::Text => "text".into(),
            Ty::Num => "an integer".into(),
            Ty::Bool => "a condition".into(),
            Ty::Duration => "a duration".into(),
            Ty::Time => "a time".into(),
            Ty::Map(..) => "a map".into(),
            Ty::Set(_) => "a set".into(),
            Ty::Record(_) => "an object".into(),
            Ty::List(_) => "a list".into(),
            Ty::Handle => "a subscription".into(),
            Ty::Var(_) => "a value".into(),
        }
    }

    fn file(&mut self, file: &File) -> Program {
        // Names stand for their expressions (ADR 0054): the rest of the checker sees them written out.
        let (expanded, errors) = crate::names::expand(file);
        self.errors.extend(errors);
        let file = &expanded;
        let mut services: Vec<(ServiceConfig, Span)> = Vec::new();
        let mut seen: BTreeMap<String, &'static str> = BTreeMap::new();
        let mut declare = |c: &mut Checker, name: &Ident, what: &'static str| {
            if let Some(prev) = seen.get(&name.name) {
                c.error(
                    name.span.clone(),
                    format!("`{}` is already defined as {prev}", name.name),
                );
            } else {
                seen.insert(name.name.clone(), what);
            }
        };

        // `now` is a built-in state (ADR 0020).
        self.states.insert(NOW.into(), Ty::Time);
        // The protocols whose requests can open sessions, for the fields of event lines (ADR 0034).
        for item in &file.items {
            if let ItemKind::Action { body, .. } = &item.kind {
                for stmt in &body.stmts {
                    if let StmtKind::Request(r) = &stmt.kind
                        && protocol::adapter(&r.protocol.name)
                            .is_some_and(|a| a.declaration().session.is_some())
                        && !self.session_protocols.contains(&r.protocol.name)
                    {
                        self.session_protocols.push(r.protocol.name.clone());
                    }
                }
            }
        }
        // Dependencies first: `command` and `env` name them and their outputs (ADR 0038, 0045).
        for item in &file.items {
            if let ItemKind::Dependency(d) = &item.kind {
                declare(self, &d.name, "a dependency");
                self.dependency_names.push(d.name.name.clone());
                if matches!(d.plays, Plays::Run { .. }) {
                    self.run_names.push(d.name.name.clone());
                }
                if let Plays::Imitate { imitation, entries } = &d.plays
                    && let Some(i) = crate::imitation::imitation(&imitation.name)
                {
                    let decl = i.declaration();
                    let points = entries
                        .iter()
                        .filter_map(|e| match e {
                            BlockEntry::Resource(r)
                                if decl.resource(&r.kind.name).is_some_and(|k| k.entry) =>
                            {
                                Some(r.name.name.clone())
                            }
                            _ => None,
                        })
                        .collect();
                    self.entry_points.insert(d.name.name.clone(), points);
                }
                if let Plays::Run { setups, .. } = &d.plays
                    && !setups.is_empty()
                {
                    let outputs = setups
                        .iter()
                        .flat_map(|s| &s.outputs)
                        .map(|o| o.name.name.clone())
                        .collect();
                    self.outputs.insert(d.name.name.clone(), outputs);
                }
            }
        }
        for item in &file.items {
            if let ItemKind::Dependency(d) = &item.kind {
                match &d.plays {
                    Plays::Imitate { imitation, entries } => {
                        if let Some(def) = self.dependency_block(d, imitation, entries) {
                            self.dependencies.push(def);
                        }
                    }
                    Plays::Run {
                        image,
                        entries,
                        setups,
                    } => {
                        if let Some(def) = self.run_block(d, image, entries, setups) {
                            self.runs.push(def);
                        }
                    }
                    Plays::Spec { file, settings } => {
                        if let Some(def) = self.spec_dependency(d, file, settings) {
                            self.dependencies.push(def);
                        }
                    }
                }
            }
        }
        // The infrastructure of a dependency imitated from its specification joins the run's (ADR 0061).
        let spans: BTreeMap<String, Span> = file
            .items
            .iter()
            .filter_map(|item| match &item.kind {
                ItemKind::Dependency(d) => Some((d.name.name.clone(), d.name.span.clone())),
                _ => None,
            })
            .collect();
        self.imitated_consumers = self.join_infrastructure(&spans);
        // Declarations first, so that order in the file does not matter.
        for item in &file.items {
            match &item.kind {
                ItemKind::Dependency(_) => {}
                // Several services run together (ADR 0041). Every block is known before any is checked,
                // since one's `command` may name another's port.
                // A service's name is used only with its port, `inventory.api`, so it may be the name of a
                // state too; not of another service or a dependency (ADR 0041). A second block of the same
                // name is reported, and not checked.
                ItemKind::Service { name, entries, .. } => {
                    if self.services.iter().any(|(n, _)| *n == name.name) {
                        self.error(
                            name.span.clone(),
                            format!("there is already a service `{}`", name.name),
                        );
                        continue;
                    }
                    if self.dependency_names.contains(&name.name) {
                        self.error(
                            name.span.clone(),
                            format!(
                                "`{}` is already a dependency; a service and a dependency need different names",
                                name.name
                            ),
                        );
                    }
                    let mut ports: Vec<String> = Vec::new();
                    for r in port_resources(entries).chain(url_resources(entries)) {
                        let port = &r.name;
                        if ports.contains(&port.name) {
                            self.error(
                                port.span.clone(),
                                format!("`{}` already has a port `{}`", name.name, port.name),
                            );
                        }
                        ports.push(port.name.clone());
                    }
                    if entries.iter().any(
                        |e| matches!(&e.kind, EntryKind::Platform(p) if p.name.name == "lambda"),
                    ) {
                        self.functions.push(name.name.clone());
                    }
                    // A setting is read by name, as a state that never changes (ADR 0031).
                    for e in entries {
                        if let EntryKind::Setting(s) = &e.kind {
                            declare(self, s, "a setting");
                            self.states.insert(s.name.clone(), Ty::Text);
                            self.setting_names.push(s.name.clone());
                        }
                    }
                    self.services.push((name.name.clone(), ports));
                }
                ItemKind::State { name, .. } => {
                    declare(self, name, "a state");
                    let ty = self.fresh();
                    self.states.insert(name.name.clone(), ty);
                }
                ItemKind::Random { name, .. } => {
                    declare(self, name, "a `random` definition");
                    if !self.randoms.contains_key(&name.name) {
                        let i = self.random_types.len();
                        self.randoms.insert(name.name.clone(), i);
                        let ty = self.fresh();
                        self.random_types.push(ty);
                    }
                }
                ItemKind::Action { name, params, .. } => {
                    declare(self, name, "an action");
                    // Generators written after `from` are `random` definitions without a name of their own.
                    for p in params {
                        let key = (name.name.clone(), p.name.name.clone());
                        if inline(p).is_some() && !self.inline_randoms.contains_key(&key) {
                            let i = self.random_types.len();
                            self.inline_randoms.insert(key, i);
                            let ty = self.fresh();
                            self.random_types.push(ty);
                        }
                    }
                }
                ItemKind::Invariant { name, .. } => declare(self, name, "an invariant"),
                ItemKind::Protocol { name, settings, .. } => self.protocol_block(name, settings),
                // Expanded away before here (ADR 0054).
                ItemKind::Let { .. } => {}
            }
        }

        for item in &file.items {
            if let ItemKind::Service { name, entries, .. } = &item.kind
                && let Some(i) = self.services.iter().position(|(n, _)| *n == name.name)
                && services.len() == i
            {
                let config = self.service(i, name, entries);
                services.push((config, name.span.clone()));
            }
        }
        self.check_references();
        self.check_setting_ports();

        // States, then `random` definitions, then actions: each needs the types of the ones before.
        // Settings are states whose values the user gives (ADR 0031).
        let mut states: Vec<(String, Expr)> = self
            .setting_names
            .iter()
            .map(|s| {
                let text = Expr {
                    kind: ExprKind::Str(Vec::new()),
                    span: 0..0,
                };
                (s.clone(), text)
            })
            .collect();
        // The `random` definitions of dependencies imitated from a specification come first (ADR 0031).
        let mut randoms = std::mem::take(&mut self.imported_randoms);
        let mut random_spans: Vec<Ident> = randoms
            .iter()
            .map(|r| Ident {
                name: r.name.clone(),
                span: 0..0,
            })
            .collect();
        let mut actions = Vec::new();
        let mut action_spans = Vec::new();
        let mut invariants = Vec::new();
        for item in &file.items {
            if let ItemKind::State { name, init } = &item.kind {
                let scope = Scope {
                    params: &BTreeMap::new(),
                    bindings: None,
                    states: false,
                    context: "a state's starting value",
                };
                let ty = self.infer(init, &scope);
                let declared = self.states[&name.name].clone();
                self.unify(&declared, &ty);
                states.push((name.name.clone(), init.clone()));
            }
        }
        for item in &file.items {
            match &item.kind {
                ItemKind::Random { name, sources } if randoms.len() == self.randoms[&name.name] => {
                    randoms.push(self.random(name, sources));
                    random_spans.push(name.clone());
                }
                ItemKind::Action { name, params, .. } => {
                    for p in params {
                        let key = (name.name.clone(), p.name.name.clone());
                        if let Some(sources) = inline(p)
                            && randoms.len() == self.inline_randoms[&key]
                        {
                            let id = Ident {
                                name: format!("{}.{}", name.name, p.name.name),
                                span: p.name.span.clone(),
                            };
                            randoms.push(self.random(&id, sources));
                            random_spans.push(id);
                        }
                    }
                }
                _ => {}
            }
        }
        if self.generators(&mut randoms, &random_spans) {
            self.never_produce(&randoms, &random_spans);
        }
        for item in &file.items {
            let checked = match &item.kind {
                ItemKind::Action { name, params, body } => {
                    action_spans.push(name.span.clone());
                    self.action(name, params, body)
                }
                ItemKind::Invariant {
                    name, conditions, ..
                } => {
                    invariants.push(self.invariant(name, conditions));
                    continue;
                }
                _ => continue,
            };
            actions.extend(checked);
        }
        self.static_definitions(&randoms, &random_spans);
        self.event_shapes();
        self.solve_deferred();
        // The reactions' bindings are resolved with the actions' (ADR 0052).
        let count = actions.len();
        actions.append(&mut self.reactions);
        self.resolve_bindings(&mut actions);
        self.reactions = actions.split_off(count);
        for (action, field, ty) in std::mem::take(&mut self.body_types) {
            let json = matches!(self.resolve(&ty), Ty::Record(_) | Ty::List(_));
            if let Some(req) = actions
                .iter_mut()
                .find(|a| a.name == action)
                .and_then(|a| a.request.as_mut())
                && json
                && !req.json.contains(&field)
            {
                req.json.push(field);
            }
        }
        if self.errors.is_empty() && !actions.is_empty() {
            let (no_earlier, no_members) = (vec![Vec::new(); randoms.len()], BTreeMap::new());
            let start = crate::random::Sources {
                earlier: &no_earlier,
                members: &no_members,
                defs: &randoms,
            };
            let ready_at_start = |a: &ActionDef| {
                a.params
                    .iter()
                    .all(|(_, r)| crate::random::ready(&randoms[*r].alts, &start))
            };
            if !actions.iter().any(ready_at_start) {
                self.error(
                    action_spans[0].clone(),
                    "no action can be chosen at the start of a test case: every action draws an argument from `earlier` or `one of`, which have nothing to draw yet; give one of them an alternative such as `or text`, or add an action without such arguments",
                );
            }
        }

        if services.is_empty() {
            self.error(
                0..0,
                "a specification needs a `service` block, such as `service my_service { image = \"…\" platform server { port api = 8080 } }`",
            );
        }
        let portless: Vec<bool> = self.services.iter().map(|(_, p)| p.is_empty()).collect();
        for ((service, span), portless) in services.iter().zip(portless) {
            // A function is invoked by its platform, through a URL or an event source (ADR 0043).
            if portless && service.lambda.is_none() && actions.iter().any(|a| a.request.is_some()) {
                self.error(
                    span.clone(),
                    format!(
                        "`{}` declares no port, so no request can reach it; add one to its platform, as in `platform server {{ port api = 8080 }}`",
                        service.name
                    ),
                );
            }
        }
        let port = services
            .first()
            .and_then(|(s, _)| s.entry_point().map(|p| format!("{}.{p}", s.name)))
            .unwrap_or_default();
        let services: Vec<ServiceConfig> = services.into_iter().map(|(s, _)| s).collect();
        let mut destinations: Vec<Destination> = Vec::new();
        for (d, span) in std::mem::take(&mut self.destinations) {
            match destinations
                .iter()
                .find(|e| e.host == d.host && e.port == d.port)
            {
                Some(e) if e.http != d.http => self.error(
                    span,
                    format!(
                        "\"{}:{}\" is expected with both `expect http` and `expect connection`; a destination is HTTP or not, in the whole specification",
                        d.host, d.port
                    ),
                ),
                Some(_) => {}
                None => destinations.push(d),
            }
        }
        let settings = protocol::adapters()
            .map(|a| {
                let name = a.declaration().name.clone();
                let s = self.settings_of(&name);
                (name, s)
            })
            .collect();
        Program {
            services,
            port,
            states,
            randoms,
            actions,
            invariants,
            uses_time: self.uses_time,
            uses_effects: self.uses_effects,
            destinations,
            settings,
            dependencies: std::mem::take(&mut self.dependencies),
            runs: std::mem::take(&mut self.runs),
            setting_names: std::mem::take(&mut self.setting_names),
            reactions: std::mem::take(&mut self.reactions),
            imitated_consumers: std::mem::take(&mut self.imitated_consumers),
            dependency_reads: std::mem::take(&mut self.dependency_reads),
        }
    }

    /// Settles the deferred checks, now that the whole file is checked. Arithmetic whose types are still
    /// open after every check has had its say takes the first combination that fits, integers if they do.
    fn solve_deferred(&mut self) {
        for (ty, element) in std::mem::take(&mut self.collections) {
            match self.resolve(&ty) {
                Ty::Map(k, _) => {
                    self.unify(&k, &element);
                }
                Ty::Set(e) | Ty::List(e) => {
                    self.unify(&e, &element);
                }
                Ty::Var(_) => {
                    let map = Ty::Map(Box::new(element), Box::new(self.fresh()));
                    self.unify(&ty, &map);
                }
                _ => {}
            }
        }
        let mut open: Vec<Deferred> = std::mem::take(&mut self.deferred);
        loop {
            let before = open.len();
            open.retain(|d| !matches!(d, Deferred::Arith { .. }) || !self.arith(d, false));
            if open.len() == before {
                break;
            }
        }
        for d in &open {
            if let Deferred::Arith { .. } = d {
                self.arith(d, true);
            }
        }
        for d in open {
            match d {
                Deferred::Arith { .. } => {}
                Deferred::Body { ty, span } => match self.resolve(&ty) {
                    Ty::Record(_) | Ty::List(_) | Ty::Text => {}
                    Ty::Var(_) => {
                        self.unify(&ty, &Ty::Text);
                    }
                    other => {
                        let found = self.describe(&other);
                        self.error(
                            span,
                            format!("`body` is text, an object or a list, but this is {found}"),
                        );
                    }
                },
                Deferred::Ordered { ty, negated, span } => match self.resolve(&ty) {
                    Ty::Var(_) => {
                        self.unify(&ty, &Ty::Num);
                    }
                    Ty::Time if negated => self.error(span, "a time cannot be negated"),
                    _ => {}
                },
                Deferred::Wire { ty, expr } => {
                    let form = match self.resolve(&ty) {
                        Ty::Time => Form::UnixSeconds,
                        Ty::Duration => Form::Seconds,
                        Ty::Handle => {
                            self.error(
                                expr.span.clone(),
                                "this is a subscription, which is never sent or matched: it names a connection the framework holds",
                            );
                            continue;
                        }
                        _ => continue,
                    };
                    let what = self.describe(&ty);
                    let converted = Expr {
                        kind: ExprKind::Convert(Box::new(expr.clone()), form),
                        span: expr.span.clone(),
                    };
                    self.error(
                        expr.span.clone(),
                        format!(
                            "this is {what}, which has no form on the wire of its own; write the form the service uses, such as `{}`",
                            format::expr(&converted)
                        ),
                    );
                }
            }
        }
    }

    /// Settles `l + r` or `l - r` if its types allow one combination, or any when `last`. Returns whether it
    /// is settled.
    fn arith(&mut self, d: &Deferred, last: bool) -> bool {
        let Deferred::Arith {
            op,
            l,
            r,
            res,
            span,
            operands,
        } = d
        else {
            unreachable!("arithmetic")
        };
        let (lt, rt, rest) = (self.resolve(l), self.resolve(r), self.resolve(res));
        let fits = |t: &Ty, a: Arith| matches!(t, Ty::Var(_)) || *t == a.ty();
        let candidates: Vec<[Arith; 3]> = ARITHMETIC
            .iter()
            .filter(|(o, [a, b, c])| o == op && fits(&lt, *a) && fits(&rt, *b) && fits(&rest, *c))
            .map(|(_, c)| *c)
            .collect();
        match candidates.as_slice() {
            [] => {
                if !self.failed_as.contains(&operands.0) && !self.failed_as.contains(&operands.1) {
                    let (a, b) = (self.describe(&lt), self.describe(&rt));
                    let mut msg = match op {
                        BinOp::Add => format!("cannot add {b} to {a}"),
                        BinOp::Sub => format!("cannot subtract {b} from {a}"),
                        _ => format!("cannot multiply {a} by {b}"),
                    };
                    let timely = |t: &Ty| matches!(t, Ty::Time | Ty::Duration);
                    if *op == BinOp::Mul {
                        if lt == Ty::Duration && rt == Ty::Duration {
                            msg.push_str("; a duration multiplies an integer, such as `1ms * n`");
                        }
                    } else if (lt == Ty::Num && timely(&rt)) || (rt == Ty::Num && timely(&lt)) {
                        msg.push_str("; an amount of time is a duration, such as `5s`");
                    }
                    self.error(span.clone(), msg);
                }
                true
            }
            [one] => {
                self.settle(l, r, res, *one);
                true
            }
            [first, ..] if last => {
                self.settle(l, r, res, *first);
                true
            }
            _ => false,
        }
    }

    fn settle(&mut self, l: &Ty, r: &Ty, res: &Ty, [a, b, c]: [Arith; 3]) {
        self.unify(l, &a.ty());
        self.unify(r, &b.ty());
        self.unify(res, &c.ty());
    }

    /// Checks that an operand of `word` can be an integer, a duration or a time.
    fn arithmetic_operand(&mut self, ty: &Ty, e: &Expr, word: &str) -> bool {
        match self.resolve(ty) {
            Ty::Text | Ty::Bool | Ty::Map(..) | Ty::Set(_) | Ty::Record(_) | Ty::List(_) => {
                let found = self.describe(ty);
                self.error(
                    e.span.clone(),
                    format!("{word} needs integers, durations or times, but this is {found}"),
                );
                false
            }
            _ => true,
        }
    }

    /// Checks an invariant: each line is a condition on the model.
    fn invariant(&mut self, name: &Ident, conditions: &[Condition]) -> InvariantDef {
        let scope = Scope {
            params: &BTreeMap::new(),
            bindings: None,
            states: true,
            context: "",
        };
        if conditions.is_empty() {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` has no conditions; an invariant holds one or more, one per line",
                    name.name
                ),
            );
        }
        for c in conditions {
            self.condition(&c.expr, &scope, "each line of an invariant");
        }
        InvariantDef {
            name: name.name.clone(),
            conditions: conditions.iter().map(|c| c.expr.clone()).collect(),
        }
    }

    /// Reports each `random` definition that can never produce a value: all its alternatives draw earlier
    /// values of definitions that never produce one, itself included.
    fn never_produce(&mut self, randoms: &[RandomDef], names: &[Ident]) {
        let mut produces = vec![false; randoms.len()];
        loop {
            let mut changed = false;
            for (i, r) in randoms.iter().enumerate() {
                if !produces[i] && r.alts.iter().any(|a| alt_produces(a, &produces)) {
                    produces[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for (i, name) in names.iter().enumerate() {
            // A definition with an alternative that failed to check has already been reported.
            if !produces[i] && !self.incomplete_randoms.contains(&i) {
                self.error(
                    name.span.clone(),
                    format!(
                        "`{}` only draws earlier values, so it has nothing to draw first; add an alternative such as `or text`",
                        name.name
                    ),
                );
            }
        }
    }

    /// Fixes the kind of every binding, now that the whole file is checked.
    fn resolve_bindings(&mut self, actions: &mut [ActionDef]) {
        for p in std::mem::take(&mut self.pending) {
            let Some(kind) = self.scalar(&p.ty, p.span) else {
                continue;
            };
            if let Some(a) = actions.iter_mut().find(|a| a.name == p.action) {
                a.rules[p.rule].bindings[p.binding].1 = kind;
            }
        }
    }

    /// The kind of value a binding of type `ty` takes from a response.
    fn scalar(&mut self, ty: &Ty, span: Span) -> Option<Scalar> {
        Some(match self.resolve(ty) {
            Ty::Text => Scalar::Text,
            Ty::Num => Scalar::Integer,
            Ty::Bool => Scalar::Bool,
            Ty::Var(_) | Ty::Handle => Scalar::Any,
            other => {
                let found = self.describe(&other);
                self.error(
                    span,
                    format!("a value taken from a response is text, an integer, `true` or `false`, but this is used as {found}"),
                );
                return None;
            }
        })
    }

    /// Checks a `service` block and collects the service's setup.
    /// Checks the `index`th `service` block.
    fn service(&mut self, index: usize, name: &Ident, entries: &[ServiceEntry]) -> ServiceConfig {
        self.current_service = Some(index);
        let mut config = ServiceConfig::new(&name.name);
        // Ports first, so that `command` and `env` can refer to them wherever they are written.
        for r in port_resources(entries) {
            let port = &r.name;
            let Some(number) = &r.value else {
                self.error(
                    port.span.clone(),
                    format!(
                        "`port {}` needs a number, such as `port {} = 8080`",
                        port.name, port.name
                    ),
                );
                continue;
            };
            // Its name is declared even when its number is wrong, so that its uses are not reported as
            // well.
            let n = match number.kind {
                ExprKind::Num(n) if (1..=65535).contains(&n) => n as u16,
                ExprKind::Num(_) => {
                    self.error(number.span.clone(), "a port number is between 1 and 65535");
                    continue;
                }
                _ => {
                    self.error(
                        number.span.clone(),
                        format!(
                            "`port {}` needs a number, such as `port {} = 8080`",
                            port.name, port.name
                        ),
                    );
                    continue;
                }
            };
            if !config.ports.is_empty() {
                self.error(
                    port.span.clone(),
                    "only one port per service is supported for now",
                );
            }
            config.ports.push((port.name.clone(), n));
        }
        let seen = self.runs_entries(entries, &mut config, "service");
        if config.lambda.is_some() {
            for e in entries {
                if let EntryKind::Env { name: var, .. } = &e.kind
                    && pbt_lambda::RESERVED_VARIABLES.contains(&var.name.as_str())
                {
                    self.error(
                        var.span.clone(),
                        format!(
                            "Lambda sets `{}` for a function, and does not let it be set",
                            var.name
                        ),
                    );
                }
            }
        }
        if !seen.contains(&"platform") {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` needs a `platform`, such as `platform server {{ port api = 8080 }}` for a service that listens on a port (ADR 0043)",
                    name.name
                ),
            );
        }
        // A service with settings, or one checked as a dependency, may have no image: it is then only ever
        // imitated (ADR 0031).
        let imitated = self.as_dependency || !self.setting_names.is_empty();
        if config.image.is_empty() && !seen.contains(&"image") && imitated {
            self.imitated_only = true;
        } else if config.image.is_empty() && !seen.contains(&"image") {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` needs an `image`, such as `image = \"python:3.12-alpine\"`",
                    name.name
                ),
            );
        }
        self.current_service = None;
        config
    }

    /// The entries of a `service` block that say what runs, which a run dependency and a setup have too
    /// (ADR 0045), into `config`; `whose` names the block in messages. The words written, once each but
    /// `layer` and `env`.
    fn runs_entries(
        &mut self,
        entries: &[ServiceEntry],
        config: &mut ServiceConfig,
        whose: &str,
    ) -> Vec<&'static str> {
        let mut seen: Vec<&'static str> = Vec::new();
        let mut env_names: Vec<&str> = Vec::new();
        for e in entries {
            let word = e.kind.word();
            if !matches!(
                e.kind,
                EntryKind::Layer { .. } | EntryKind::Env { .. } | EntryKind::Setting(_)
            ) {
                if seen.contains(&word) {
                    self.error(
                        e.span.clone(),
                        format!("there is already a `{word}` in this {whose}"),
                    );
                    continue;
                }
                seen.push(word);
            }
            match &e.kind {
                // Declared with the other names (ADR 0031).
                EntryKind::Setting(_) => {}
                EntryKind::Image(v) => {
                    if let Some(image) = self.literal(v, "the image", "\"python:3.12-alpine\"") {
                        if image.is_empty() {
                            self.error(v.span.clone(), "the image cannot be empty");
                        }
                        config.image = image;
                    }
                }
                EntryKind::Layer { dir, at } => {
                    let dir = self.literal(dir, "a layer's directory", "\".\"");
                    let path = self.literal(at, "where a layer appears", "\"/app\"");
                    if let Some(p) = &path
                        && !p.starts_with('/')
                    {
                        self.error(at.span.clone(), "where a layer appears must be an absolute path, such as \"/app\"");
                    }
                    if let (Some(d), Some(p)) = (dir, path) {
                        config.layers.push((d, p));
                    }
                }
                EntryKind::Workdir(v) => {
                    config.workdir = self.literal(v, "`workdir`", "\"/app\"");
                }
                EntryKind::Command(v) => match &v.kind {
                    ExprKind::List { items, rest: false } if !items.is_empty() => {
                        let parts: Vec<Template> =
                            items.iter().filter_map(|i| self.template(i)).collect();
                        if parts.len() == items.len() {
                            config.command = Some(parts);
                        }
                    }
                    _ => self.error(
                        v.span.clone(),
                        "`command` is a list of strings, such as [\"./server\", \"--port\", \"{api}\"]",
                    ),
                },
                EntryKind::Env { name, value } => {
                    if env_names.contains(&name.name.as_str()) {
                        self.error(name.span.clone(), format!("`{}` is already set", name.name));
                        continue;
                    }
                    env_names.push(&name.name);
                    if let Some(t) = self.template(value) {
                        config.env.push((name.name.clone(), t));
                    }
                }
                EntryKind::Platform(p) => config.lambda = self.platform(p),
                EntryKind::ReadyTimeout(v) => match v.kind {
                    ExprKind::Duration(n, unit) => {
                        config.ready_timeout = std::time::Duration::from_millis(n * unit.millis());
                    }
                    _ => self.error(v.span.clone(), "`ready_timeout` is a duration, such as `10s`"),
                },
                EntryKind::MemoryLimit(v) => match v.kind {
                    ExprKind::Size(n, unit) if n > 0 => match n.checked_mul(unit.bytes()) {
                        Some(bytes) => config.memory_limit = Some(bytes),
                        None => self.error(v.span.clone(), "this size is too large"),
                    },
                    ExprKind::Size(..) => {
                        self.error(v.span.clone(), "a `memory_limit` of nothing leaves no room for the service")
                    }
                    _ => self.error(
                        v.span.clone(),
                        "`memory_limit` is a size, such as `40MiB`",
                    ),
                },
            }
        }
        seen
    }

    /// Checks a `platform` block's settings and resources against its platform's declaration (ADR 0043), and
    /// gives a function's setup on `lambda`. The ports of `server` are collected with the service's setup.
    fn platform(&mut self, p: &Platform) -> Option<LambdaConfig> {
        match p.name.name.as_str() {
            "server" => {
                self.server(p);
                None
            }
            "lambda" => Some(self.lambda(p)),
            other => {
                self.error(
                    p.name.span.clone(),
                    format!("`{other}` is not a platform; the platforms are `server` and `lambda`"),
                );
                None
            }
        }
    }

    fn server(&mut self, p: &Platform) {
        for entry in &p.entries {
            match entry {
                BlockEntry::Setting(line) => self.error(
                    line.name.span.clone(),
                    format!("`server` has no settings; `{}` is not one", line.name.name),
                ),
                BlockEntry::Resource(r) if r.kind.name != "port" => self.error(
                    r.kind.span.clone(),
                    format!(
                        "`{}` is not a kind of resource of `server`; its resources are `port`",
                        r.kind.name
                    ),
                ),
                // A port's number is checked with the service's setup.
                BlockEntry::Resource(_) => {}
            }
        }
    }

    fn lambda(&mut self, p: &Platform) -> LambdaConfig {
        let mut config = LambdaConfig {
            timeout: LambdaConfig::DEFAULT_TIMEOUT,
            handler: None,
            region: LambdaConfig::DEFAULT_REGION.to_string(),
            url: None,
            event_sources: Vec::new(),
            maximum_retry_attempts: LambdaConfig::DEFAULT_RETRY_ATTEMPTS,
            maximum_event_age: LambdaConfig::DEFAULT_EVENT_AGE,
            on_failure: None,
        };
        let mut seen: Vec<&str> = Vec::new();
        for entry in &p.entries {
            match entry {
                BlockEntry::Setting(line) => {
                    let key = line.name.name.as_str();
                    if seen.contains(&key) {
                        self.error(line.name.span.clone(), format!("`{key}` is already set"));
                        continue;
                    }
                    seen.push(key);
                    match key {
                        "timeout" => match line.value.kind {
                            ExprKind::Duration(n, unit)
                                if (1..=900_000).contains(&(n * unit.millis())) =>
                            {
                                config.timeout =
                                    std::time::Duration::from_millis(n * unit.millis());
                            }
                            ExprKind::Duration(..) => self.error(
                                line.value.span.clone(),
                                "a function's `timeout` is at most 15 minutes, as Lambda's is",
                            ),
                            _ => self.error(
                                line.value.span.clone(),
                                "`timeout` is a duration, such as `3s`",
                            ),
                        },
                        "handler" => {
                            config.handler = self.literal(&line.value, "`handler`", "\"main\"");
                        }
                        "region" => {
                            if let Some(r) = self.literal(&line.value, "`region`", "\"eu-west-1\"")
                            {
                                config.region = r;
                            }
                        }
                        "maximum_retry_attempts" => match line.value.kind {
                            ExprKind::Num(n) if (0..=2).contains(&n) => {
                                config.maximum_retry_attempts = n as u32;
                            }
                            _ => self.error(
                                line.value.span.clone(),
                                "`maximum_retry_attempts` is 0, 1 or 2, as Lambda's is",
                            ),
                        },
                        "maximum_event_age" => match line.value.kind {
                            ExprKind::Duration(n, unit)
                                if (60_000..=21_600_000).contains(&(n * unit.millis())) =>
                            {
                                config.maximum_event_age =
                                    std::time::Duration::from_millis(n * unit.millis());
                            }
                            _ => self.error(
                                line.value.span.clone(),
                                "`maximum_event_age` is a duration from `1m` to `6h`, as Lambda's is",
                            ),
                        },
                        "on_failure" => match &line.value.kind {
                            ExprKind::Read(d, q) => {
                                let ty = pbt_imitation::Type::Reference {
                                    imitation: "sqs",
                                    kind: "queue",
                                };
                                self.references.push((
                                    ty,
                                    format!("{}.{}", d.name, q.name),
                                    line.value.span.clone(),
                                ));
                                config.on_failure = Some((d.name.clone(), q.name.clone()));
                            }
                            _ => self.error(
                                line.value.span.clone(),
                                "`on_failure` names a queue of an imitated SQS dependency, such as `sqs.failed`",
                            ),
                        },
                        _ => self.error(
                            line.name.span.clone(),
                            format!(
                                "`{key}` is neither a setting nor a kind of resource of `lambda`; its settings are `timeout`, `handler`, `region`, `maximum_retry_attempts`, `maximum_event_age` and `on_failure`, and its resources `url` and `event_source`"
                            ),
                        ),
                    }
                }
                BlockEntry::Resource(r) => match r.kind.name.as_str() {
                    "url" => {
                        if let Some(v) = &r.value {
                            self.error(
                                v.span.clone(),
                                format!("a function URL is written `url {}`", r.name.name),
                            );
                        } else if let Some(s) = r.settings.first() {
                            self.error(
                                s.name.span.clone(),
                                format!(
                                    "a function URL has no settings; `{}` is not one",
                                    s.name.name
                                ),
                            );
                        }
                        if config.url.is_some() {
                            self.error(
                                r.name.span.clone(),
                                "a function has at most one URL, as on Lambda",
                            );
                            continue;
                        }
                        config.url = Some(r.name.name.clone());
                    }
                    "event_source" => {
                        if let Some(v) = &r.value {
                            self.error(
                                v.span.clone(),
                                "an event source's settings go in `{ … }`, such as `{ queue = sqs.events }`",
                            );
                            continue;
                        }
                        if config.event_sources.iter().any(|e| e.name == r.name.name) {
                            self.error(
                                r.name.span.clone(),
                                format!("there is already an event source `{}`", r.name.name),
                            );
                            continue;
                        }
                        if let Some(e) = self.event_source(r) {
                            config.event_sources.push(e);
                        }
                    }
                    "port" => self.error(
                        r.kind.span.clone(),
                        "a function has no ports: it asks Lambda for work, and is reached through a `url`, such as `url public`",
                    ),
                    other => self.error(
                        r.kind.span.clone(),
                        format!(
                            "`{other}` is not a kind of resource of `lambda`; its resources are `url` and `event_source`"
                        ),
                    ),
                },
            }
        }
        config
    }

    /// An `event_source` resource of `lambda`: an SQS queue of an imitated dependency, and how its poller
    /// invokes the function (ADR 0043).
    fn event_source(&mut self, r: &ResourceBlock) -> Option<EventSourceConfig> {
        let mut queue = None;
        let mut batch_size = 10;
        let mut report = false;
        let mut seen: Vec<&str> = Vec::new();
        for line in &r.settings {
            let key = line.name.name.as_str();
            if seen.contains(&key) {
                self.error(line.name.span.clone(), format!("`{key}` is already set"));
                continue;
            }
            seen.push(key);
            match (key, &line.value.kind) {
                ("queue", ExprKind::Read(d, q)) => {
                    let Some(def) = self.dependencies.iter().find(|x| x.name == d.name) else {
                        let known = protocol::names(self.dependency_names.iter().map(String::as_str));
                        self.error(
                            d.span.clone(),
                            format!("`{}` is not a dependency; the dependencies are {known}", d.name),
                        );
                        continue;
                    };
                    if def.imitation != "sqs" {
                        self.error(
                            d.span.clone(),
                            format!(
                                "an event source reads an SQS queue, but `{}` imitates `{}`",
                                d.name, def.imitation
                            ),
                        );
                        continue;
                    }
                    if !def.resources.iter().any(|x| x.kind == "queue" && x.name == q.name) {
                        let known = protocol::names(def.resources.iter().map(|x| x.name.as_str()));
                        self.error(
                            q.span.clone(),
                            format!(
                                "`{}` is not a queue of `{}`; its queues are {known}",
                                q.name, d.name
                            ),
                        );
                        continue;
                    }
                    queue = Some((d.name.clone(), q.name.clone()));
                }
                ("queue", _) => self.error(
                    line.value.span.clone(),
                    "`queue` names a queue of a dependency, such as `sqs.events`",
                ),
                ("batch_size", ExprKind::Num(n)) if (1..=10).contains(n) => batch_size = *n as u64,
                ("batch_size", _) => self.error(
                    line.value.span.clone(),
                    "`batch_size` is a number of messages from 1 to 10",
                ),
                ("report_batch_item_failures", ExprKind::Bool(b)) => report = *b,
                ("report_batch_item_failures", _) => self.error(
                    line.value.span.clone(),
                    "`report_batch_item_failures` is `true` or `false`",
                ),
                _ => self.error(
                    line.name.span.clone(),
                    format!(
                        "`{key}` is not a setting of an event source; its settings are `queue`, `batch_size` and `report_batch_item_failures`"
                    ),
                ),
            }
        }
        if !seen.contains(&"queue") {
            self.error(
                r.name.span.clone(),
                format!(
                    "the event source `{}` needs a `queue`, such as `queue = sqs.events`",
                    r.name.name
                ),
            );
        }
        let (dependency, queue) = queue?;
        Some(EventSourceConfig {
            name: r.name.name.clone(),
            dependency,
            queue,
            batch_size,
            report_batch_item_failures: report,
        })
    }

    /// What a service's entry points are called, one and several: ports, or a function's URL (ADR 0043).
    fn entry_word(&self, service: &str) -> (&'static str, &'static str) {
        if self.functions.iter().any(|f| f == service) {
            ("URL", "URLs")
        } else {
            ("port", "ports")
        }
    }

    /// The names of a service's ports, by the service's name.
    fn ports_of(&self, service: &str) -> Option<&[String]> {
        self.services
            .iter()
            .find(|(n, _)| n == service)
            .map(|(_, ports)| ports.as_slice())
    }

    /// The first service's name and its first port's, for examples in messages.
    fn example_port(&self) -> (&str, &str) {
        self.services
            .first()
            .map_or(("<service>", "api"), |(s, ports)| {
                (s.as_str(), ports.first().map_or("api", String::as_str))
            })
    }

    /// A plain string, without `{…}`.
    fn literal(&mut self, e: &Expr, what: &str, example: &str) -> Option<String> {
        match &e.kind {
            ExprKind::Raw { text, .. } => Some(text.clone()),
            ExprKind::Str(parts) if parts.iter().all(|p| matches!(p, StrPart::Lit(_))) => Some(
                parts
                    .iter()
                    .map(|p| match p {
                        StrPart::Lit(s) => s.as_str(),
                        StrPart::Interp(_) => unreachable!(),
                    })
                    .collect(),
            ),
            ExprKind::Str(_) => {
                self.error(e.span.clone(), format!("`{{…}}` cannot be used in {what}"));
                None
            }
            _ => {
                self.error(
                    e.span.clone(),
                    format!("{what} must be a string, such as {example}"),
                );
                None
            }
        }
    }

    /// A string in `command` or `env`, whose `{…}` parts may only name the service's own ports, a
    /// dependency, a port of a service, `{<service>.<port>}` (ADR 0041), or an output of a dependency's
    /// setup, `{<dependency>.<output>}` (ADR 0045). A run dependency and a setup start before any service,
    /// and before any output is written, so their strings may name dependencies only.
    fn template(&mut self, e: &Expr) -> Option<Template> {
        let ExprKind::Str(parts) = &e.kind else {
            self.error(e.span.clone(), "expected a string");
            return None;
        };
        let own: Vec<String> = self
            .current_service
            .map(|i| self.services[i].1.clone())
            .unwrap_or_default();
        let mut out = Vec::new();
        let mut ok = true;
        for p in parts {
            match p {
                StrPart::Lit(s) => out.push(TemplatePart::Lit(s.clone())),
                StrPart::Interp(inner) => match &inner.kind {
                    ExprKind::Name(n) if own.contains(n) => out.push(TemplatePart::Port(n.clone())),
                    // A dependency imitated from a specification with several services reached over HTTP has
                    // no one address (ADR 0061).
                    ExprKind::Name(n)
                        if self.spec_deps.get(n).is_some_and(|i| i.ports.len() > 1) =>
                    {
                        let ports = self.spec_deps[n]
                            .ports
                            .iter()
                            .map(|(e, _)| format!("`{{{n}.{e}}}`"))
                            .collect::<Vec<_>>();
                        self.error(
                            inner.span.clone(),
                            format!(
                                "`{n}` is reached at several ports; name one: {}",
                                ports.join(", ")
                            ),
                        );
                        ok = false;
                    }
                    // A dependency whose block has a mistake is reported there.
                    ExprKind::Name(n) if self.dependency_names.contains(n) => {
                        out.push(TemplatePart::Dependency(n.clone()))
                    }
                    ExprKind::Name(n) => {
                        let known = own
                            .iter()
                            .map(|p| format!("`{p}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let hint = if known.is_empty() {
                            "the service declares no ports".to_string()
                        } else {
                            format!("the service's ports are {known}")
                        };
                        let message = if self.ports_of(n).is_some() {
                            format!(
                                "`{n}` is a service; name one of its ports, as in `{{{n}.{}}}`, for the address it is reached at",
                                self.ports_of(n)
                                    .and_then(|p| p.first())
                                    .map_or("api", String::as_str)
                            )
                        } else if self.dependency_names.is_empty() {
                            format!("`{n}` is not a port of the service; {hint}")
                        } else {
                            let deps =
                                protocol::names(self.dependency_names.iter().map(String::as_str));
                            format!(
                                "`{n}` is neither a port of the service nor a dependency; {hint}, and its dependencies {deps}"
                            )
                        };
                        self.error(inner.span.clone(), message);
                        ok = false;
                    }
                    // The port of a dependency imitated from a specification is reached where the
                    // dependency is (ADR 0031).
                    ExprKind::Read(dependency, port)
                        if self.spec_deps.get(&dependency.name).is_some_and(
                            |i| matches!(i.ports.as_slice(), [(e, _)] if *e == port.name),
                        ) =>
                    {
                        out.push(TemplatePart::Dependency(dependency.name.clone()))
                    }
                    // An entry point of an imitated dependency, such as an API of a gateway (ADR 0048).
                    ExprKind::Read(dependency, resource)
                        if self.is_entry_point(&dependency.name, &resource.name) =>
                    {
                        if self.current_service.is_some() {
                            out.push(TemplatePart::Address(
                                dependency.name.clone(),
                                resource.name.clone(),
                            ));
                        } else {
                            self.error(
                                inner.span.clone(),
                                "a dependency and a setup start before the imitations' entry points listen; only a service's `command` and `env` can use one",
                            );
                            ok = false;
                        }
                    }
                    // Not a port of a dependency imitated from a specification (ADR 0061).
                    ExprKind::Read(dependency, port)
                        if self.spec_deps.contains_key(&dependency.name) =>
                    {
                        let ports = &self.spec_deps[&dependency.name].ports;
                        let known = protocol::names(ports.iter().map(|(e, _)| e.as_str()));
                        let its = if ports.len() == 1 {
                            "its port is"
                        } else {
                            "its ports are"
                        };
                        self.error(
                            port.span.clone(),
                            format!(
                                "`{}` is not a port of `{}`; {its} {known}",
                                port.name, dependency.name
                            ),
                        );
                        ok = false;
                    }
                    ExprKind::Read(dependency, output)
                        if self.dependency_names.contains(&dependency.name) =>
                    {
                        match self.output(dependency, output) {
                            Some(()) if self.current_service.is_some() => out.push(
                                TemplatePart::Output(dependency.name.clone(), output.name.clone()),
                            ),
                            Some(()) => {
                                self.error(
                                    inner.span.clone(),
                                    "a dependency and a setup start before any output is written; only a service's `command` and `env` can use one",
                                );
                                ok = false;
                            }
                            None => ok = false,
                        }
                    }
                    ExprKind::Read(service, _) if self.current_service.is_none() => {
                        self.error(
                            service.span.clone(),
                            "the dependencies start before the services, and cannot be given a service's address",
                        );
                        ok = false;
                    }
                    ExprKind::Read(service, port) => match self.ports_of(&service.name) {
                        Some(ports) if ports.contains(&port.name) => out.push(
                            TemplatePart::Address(service.name.clone(), port.name.clone()),
                        ),
                        Some(ports) => {
                            let known = ports
                                .iter()
                                .map(|p| format!("`{p}`"))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let (one, many) = self.entry_word(&service.name);
                            self.error(
                                port.span.clone(),
                                format!(
                                    "`{}` is not a {one} of `{}`; its {many} are {known}",
                                    port.name, service.name
                                ),
                            );
                            ok = false;
                        }
                        None => {
                            let known =
                                protocol::names(self.services.iter().map(|(n, _)| n.as_str()));
                            self.error(
                                service.span.clone(),
                                format!(
                                    "`{}` is not a service; the services are {known}",
                                    service.name
                                ),
                            );
                            ok = false;
                        }
                    },
                    _ => {
                        self.error(
                            inner.span.clone(),
                            "only a port's or a dependency's name can be used inside `{…}` here, such as `{api}`, or a port of a service, such as `{inventory.api}`",
                        );
                        ok = false;
                    }
                },
            }
        }
        ok.then_some(Template(out))
    }

    /// Checks that `<dependency>.<output>` names an output its setup declares (ADR 0045).
    /// Whether `resource` is an entry point of the imitated dependency `dependency` (ADR 0048).
    fn is_entry_point(&self, dependency: &str, resource: &str) -> bool {
        self.entry_points
            .get(dependency)
            .is_some_and(|e| e.iter().any(|r| r == resource))
    }

    fn output(&mut self, dependency: &Ident, output: &Ident) -> Option<()> {
        if !self.run_names.contains(&dependency.name) {
            self.error(
                dependency.span.clone(),
                format!(
                    "`{}` is imitated, and has no outputs; only a dependency run from its image has, from its `setup`",
                    dependency.name
                ),
            );
            return None;
        }
        match self.outputs.get(&dependency.name) {
            Some(outputs) if outputs.contains(&output.name) => Some(()),
            Some(outputs) if outputs.is_empty() => {
                self.error(
                    output.span.clone(),
                    format!(
                        "`{}`'s setup declares no outputs; one it writes is declared with `output {}`",
                        dependency.name, output.name
                    ),
                );
                None
            }
            Some(outputs) => {
                let known = protocol::names(outputs.iter().map(String::as_str));
                self.error(
                    output.span.clone(),
                    format!(
                        "`{}` is not an output of `{}`'s setup; its outputs are {known}",
                        output.name, dependency.name
                    ),
                );
                None
            }
            None => {
                self.error(
                    output.span.clone(),
                    format!(
                        "`{}` has no `setup`, and so no outputs; a setup declares them with `output {}`",
                        dependency.name, output.name
                    ),
                );
                None
            }
        }
    }

    fn random(&mut self, name: &Ident, sources: &[Source]) -> RandomDef {
        let index = match self.randoms.get(&name.name) {
            Some(&i) => i,
            None => {
                let (action, param) = name.name.split_once('.').expect("an inline definition");
                self.inline_randoms[&(action.to_string(), param.to_string())]
            }
        };
        let def_ty = self.random_types[index].clone();
        let (alts, complete) = self.alternatives(sources, &def_ty, &name.name, false);
        if !complete {
            self.incomplete_randoms.insert(index);
        }
        RandomDef {
            name: name.name.clone(),
            alts,
        }
    }

    /// Checks generators separated by `or`, which all draw values of type `ty`. `absent` is allowed only
    /// for a field. Returns the checked alternatives, and whether all of them checked.
    fn alternatives(
        &mut self,
        sources: &[Source],
        ty: &Ty,
        what: &str,
        field: bool,
    ) -> (Vec<Alt>, bool) {
        let mut alts = Vec::new();
        for s in sources {
            if let SourceKind::Absent = s.kind {
                if field {
                    alts.push(Alt::Absent);
                } else {
                    self.error(
                        s.span.clone(),
                        "`absent` leaves a field out, so it can only be a field's value, as in `\"note\": absent or text`",
                    );
                }
                continue;
            }
            let Some((alt, alt_ty)) = self.generator(s) else {
                continue;
            };
            alts.push(alt);
            if !self.unify(ty, &alt_ty) {
                let (a, b) = (self.describe(ty), self.describe(&alt_ty));
                self.error(
                    s.span.clone(),
                    format!("`{what}` draws {a}, but this alternative draws {b}"),
                );
            }
        }
        let complete = alts.len() == sources.len();
        (alts, complete)
    }

    /// Checks one generator, and returns it with the type of what it draws.
    fn generator(&mut self, s: &Source) -> Option<(Alt, Ty)> {
        Some(match &s.kind {
            SourceKind::Earlier(of) => match self.randoms.get(&of.name) {
                Some(&i) => (Alt::Earlier(i), self.random_types[i].clone()),
                None => {
                    let msg = if self.states.contains_key(&of.name) {
                        format!(
                            "`{}` is a state; `earlier` takes a `random` definition, and `one of {}` draws from a state",
                            of.name, of.name
                        )
                    } else {
                        format!("`{}` is not a `random` definition", of.name)
                    };
                    self.error(of.span.clone(), msg);
                    return None;
                }
            },
            SourceKind::Ref(of) | SourceKind::Invalid(of) => match self.randoms.get(&of.name) {
                Some(&i) => {
                    let alt = if let SourceKind::Invalid(_) = s.kind {
                        self.static_uses.push((i, of.span.clone(), "`invalid`"));
                        Alt::Invalid(i)
                    } else {
                        Alt::Ref(i)
                    };
                    (alt, self.random_types[i].clone())
                }
                None => {
                    let msg = if self.states.contains_key(&of.name) {
                        format!(
                            "`{}` is a state; `one of {}` draws from a state",
                            of.name, of.name
                        )
                    } else {
                        format!("`{}` is not a `random` definition", of.name)
                    };
                    self.error(of.span.clone(), msg);
                    return None;
                }
            },
            SourceKind::Text => (Alt::Text, Ty::Text),
            SourceKind::TextLength(lo, hi) => {
                (Alt::TextLength(*lo as usize, *hi as usize), Ty::Text)
            }
            SourceKind::Matching(re, span) => match pattern::parse(re) {
                Ok(node) => {
                    let full = regex::Regex::new(&format!("^(?:{re})$"))
                        .expect("the dialect is a subset of the regex crate's");
                    (Alt::Matching(node, full), Ty::Text)
                }
                Err(e) => {
                    let at = span.start + e.at;
                    self.error(at..at + e.len.max(1), e.message);
                    return None;
                }
            },
            SourceKind::Integer(lo, hi) => (Alt::Integer(*lo, *hi), Ty::Num),
            SourceKind::Duration((lo, lu), (hi, hu)) => {
                let millis = |n: i64, u: DurationUnit| n.checked_mul(u.millis() as i64);
                match (millis(*lo, *lu), millis(*hi, *hu)) {
                    (Some(lo), Some(hi)) => {
                        let step = lu.min(hu).millis() as i64;
                        (Alt::Duration { lo, hi, step }, Ty::Duration)
                    }
                    _ => {
                        self.error(s.span.clone(), "this duration is too long");
                        return None;
                    }
                }
            }
            SourceKind::OneOf(state) => match self.states.get(&state.name).cloned() {
                Some(st) => match self.element(&st) {
                    Some(elem) => (Alt::OneOf(state.name.clone()), elem),
                    None => {
                        let found = self.describe(&st);
                        self.error(
                            state.span.clone(),
                            format!(
                                "`one of` needs a map or a set, but `{}` is {found}",
                                state.name
                            ),
                        );
                        return None;
                    }
                },
                None => {
                    let msg = if self.randoms.contains_key(&state.name) {
                        format!(
                            "`{}` is a `random` definition; `one of` draws from a state, and `earlier {}` reuses drawn values",
                            state.name, state.name
                        )
                    } else {
                        format!("`{}` is not a state", state.name)
                    };
                    self.error(state.span.clone(), msg);
                    return None;
                }
            },
            SourceKind::Literal(e) => {
                let (v, ty) = match &e.kind {
                    ExprKind::Str(parts) => (
                        Value::Text(
                            parts
                                .iter()
                                .map(|p| match p {
                                    StrPart::Lit(s) => s.as_str(),
                                    StrPart::Interp(_) => unreachable!("parsed without `{{…}}`"),
                                })
                                .collect(),
                        ),
                        Ty::Text,
                    ),
                    ExprKind::Raw { text, .. } => (Value::Text(text.clone()), Ty::Text),
                    ExprKind::Num(n) => (Value::Num(*n), Ty::Num),
                    ExprKind::Bool(b) => (Value::Bool(*b), Ty::Bool),
                    ExprKind::Null => (Value::Null, self.fresh()),
                    _ => {
                        self.error(
                            e.span.clone(),
                            "a literal generator is text, an integer, `true`, `false` or `null`",
                        );
                        return None;
                    }
                };
                (Alt::Literal(v), ty)
            }
            SourceKind::Absent => unreachable!("handled by `alternatives`"),
            SourceKind::Object { spread, fields } => {
                let mut types = BTreeMap::new();
                let mut checked = Vec::new();
                let mut ok = true;
                for (i, f) in fields.iter().enumerate() {
                    if fields[..i].iter().any(|g| g.key == f.key) {
                        self.error(
                            f.key_span.clone(),
                            format!("the field \"{}\" appears twice", f.key),
                        );
                        ok = false;
                        continue;
                    }
                    let ty = self.fresh();
                    let (alts, complete) =
                        self.alternatives(&f.alts, &ty, &format!("\"{}\"", f.key), true);
                    ok &= complete;
                    if !alts.is_empty() && alts.iter().all(|a| matches!(a, Alt::Absent)) {
                        self.error(
                            f.key_span.clone(),
                            format!(
                                "\"{}\" is always left out; write it only if it can be present",
                                f.key
                            ),
                        );
                    }
                    types.insert(f.key.clone(), ty);
                    checked.push((f.key.clone(), alts));
                }
                let ty = self.new_record(types);
                let spread = match spread {
                    Some(name) => match self.randoms.get(&name.name) {
                        Some(&j) => {
                            let Ty::Record(r) = ty else { unreachable!() };
                            self.spreads.push((r, j, name.span.clone()));
                            Some(j)
                        }
                        None => {
                            self.error(
                                name.span.clone(),
                                format!("`{}` is not a `random` definition", name.name),
                            );
                            return None;
                        }
                    },
                    None => None,
                };
                if !ok {
                    return None;
                }
                (
                    Alt::Object {
                        spread,
                        fields: checked,
                    },
                    ty,
                )
            }
            SourceKind::List {
                element,
                unique,
                lo,
                hi,
            } => {
                if let SourceKind::Absent = element.kind {
                    self.error(element.span.clone(), "a list's elements cannot be `absent`");
                    return None;
                }
                let (alt, ty) = self.generator(element)?;
                if let Some(Unique::By(f)) = unique {
                    self.unique_fields
                        .push((ty.clone(), f.clone(), s.span.clone()));
                }
                (
                    Alt::List {
                        element: Box::new(alt),
                        unique: unique.clone(),
                        lo: *lo as usize,
                        hi: *hi as usize,
                    },
                    Ty::List(Box::new(ty)),
                )
            }
        })
    }

    /// Checks what can only be checked once every `random` definition is: definitions that refer to
    /// themselves, `...<random>` (whose fields are copied in) and `unique by`. Returns false when a
    /// definition refers to itself, which makes the other checks meaningless.
    fn generators(&mut self, randoms: &mut [RandomDef], names: &[Ident]) -> bool {
        // Cycles through names, spreads, lists and objects; `earlier` may refer to itself.
        fn refs(a: &Alt, out: &mut Vec<usize>) {
            match a {
                Alt::Ref(j) | Alt::Invalid(j) => out.push(*j),
                Alt::Object { spread, fields } => {
                    out.extend(spread);
                    for (_, alts) in fields {
                        alts.iter().for_each(|a| refs(a, out));
                    }
                }
                Alt::List { element, .. } => refs(element, out),
                _ => {}
            }
        }
        let edges: Vec<Vec<usize>> = randoms
            .iter()
            .map(|r| {
                let mut out = Vec::new();
                r.alts.iter().for_each(|a| refs(a, &mut out));
                out
            })
            .collect();
        let mut cyclic = vec![false; randoms.len()];
        for start in 0..randoms.len() {
            let mut stack = edges[start].clone();
            let mut seen = vec![false; randoms.len()];
            while let Some(j) = stack.pop() {
                if j == start {
                    cyclic[start] = true;
                    break;
                }
                if !std::mem::replace(&mut seen[j], true) {
                    stack.extend(&edges[j]);
                }
            }
        }
        for (i, name) in names.iter().enumerate() {
            if cyclic[i] {
                self.error(
                    name.span.clone(),
                    format!(
                        "`{}` refers to itself; a `random` definition cannot be recursive",
                        name.name
                    ),
                );
            }
        }
        if cyclic.iter().any(|c| *c) {
            return false;
        }

        // `...<random>` copies the fields of a definition that draws one object.
        fn flatten(i: usize, randoms: &mut [RandomDef], done: &mut [bool], bad: &mut Vec<usize>) {
            if done[i] {
                return;
            }
            done[i] = true;
            let mut alts = std::mem::take(&mut randoms[i].alts);
            for a in &mut alts {
                flatten_alt(a, randoms, done, bad);
            }
            randoms[i].alts = alts;
        }
        fn flatten_alt(
            a: &mut Alt,
            randoms: &mut [RandomDef],
            done: &mut [bool],
            bad: &mut Vec<usize>,
        ) {
            match a {
                Alt::Object { spread, fields } => {
                    for (_, alts) in fields.iter_mut() {
                        for a in alts {
                            flatten_alt(a, randoms, done, bad);
                        }
                    }
                    if let Some(j) = spread.take() {
                        flatten(j, randoms, done, bad);
                        match randoms[j].alts.as_slice() {
                            [Alt::Object { fields: theirs, .. }] => {
                                let mut merged: Vec<(String, Vec<Alt>)> = theirs
                                    .iter()
                                    .filter(|(k, _)| !fields.iter().any(|(f, _)| f == k))
                                    .cloned()
                                    .collect();
                                merged.append(fields);
                                *fields = merged;
                            }
                            _ => bad.push(j),
                        }
                    }
                }
                Alt::List { element, .. } => flatten_alt(element, randoms, done, bad),
                _ => {}
            }
        }
        let mut done = vec![false; randoms.len()];
        let mut bad = Vec::new();
        for i in 0..randoms.len() {
            flatten(i, randoms, &mut done, &mut bad);
        }
        for (r, j, span) in std::mem::take(&mut self.spreads) {
            if self.incomplete_randoms.contains(&j) {
                continue;
            }
            if bad.contains(&j) {
                self.error(
                    span,
                    format!("`...{}` copies the fields of one object, but `{}` does not draw exactly one object", names[j].name, names[j].name),
                );
                continue;
            }
            if let Ty::Record(theirs) = self.resolve(&self.random_types[j].clone()) {
                let mine = self.fields_of(r);
                for (k, t) in self.fields_of(theirs) {
                    if !mine.contains_key(&k) {
                        let f = self.field(r, &k);
                        self.unify(&f, &t);
                    }
                }
            }
        }

        for (ty, field, span) in std::mem::take(&mut self.unique_fields) {
            let has = match self.resolve(&ty) {
                Ty::Record(r) => self.fields_of(r).contains_key(&field),
                _ => false,
            };
            if !has {
                self.error(
                    span,
                    format!("`unique by \"{field}\"` needs elements that are objects with the field \"{field}\""),
                );
            }
        }

        true
    }

    /// Checks that the definitions `in` and `invalid` use do not depend on the test case.
    fn static_definitions(&mut self, randoms: &[RandomDef], names: &[Ident]) {
        fn dynamic(a: &Alt, randoms: &[RandomDef]) -> Option<&'static str> {
            match a {
                Alt::Earlier(_) => Some("`earlier`"),
                Alt::OneOf(_) => Some("`one of`"),
                Alt::Invalid(_) => Some("`invalid`"),
                Alt::Ref(j) => randoms[*j].alts.iter().find_map(|a| dynamic(a, randoms)),
                Alt::Object { fields, .. } => fields
                    .iter()
                    .find_map(|(_, alts)| alts.iter().find_map(|a| dynamic(a, randoms))),
                Alt::List { element, .. } => dynamic(element, randoms),
                _ => None,
            }
        }
        for (j, span, what) in std::mem::take(&mut self.static_uses) {
            if let Some(why) = randoms[j].alts.iter().find_map(|a| dynamic(a, randoms)) {
                self.error(
                    span,
                    format!("{what} needs a definition whose values do not depend on the test case, but `{}` uses {why}", names[j].name),
                );
            }
        }
    }

    /// The type of what is `in` a value of type `ty`: a set's elements or a map's keys. A type not known yet
    /// is taken to be a map, as in version 1.
    fn element(&mut self, ty: &Ty) -> Option<Ty> {
        match self.resolve(ty) {
            Ty::Map(k, _) => Some(*k),
            Ty::Set(e) | Ty::List(e) => Some(*e),
            // What kind of collection it is may be stated later in the file; until the end, its elements
            // are only known to be one type. Unstated, it is a map.
            Ty::Var(_) => {
                let key = self.fresh();
                self.collections.push((ty.clone(), key.clone()));
                Some(key)
            }
            _ => None,
        }
    }

    fn action(&mut self, name: &Ident, params: &[Param], body: &Block) -> Option<ActionDef> {
        let errors_before = self.errors.len();
        let expanded = self.expand(body);
        let body = &expanded;
        self.current_action = name.name.clone();
        // A reaction sees what its action saw as its arguments (ADR 0052).
        let mut param_types = self.extra_params.take().unwrap_or_default();
        let mut checked_params = Vec::new();
        for p in params {
            if param_types.contains_key(&p.name.name) {
                self.error(
                    p.name.span.clone(),
                    format!(
                        "`{}` is already an argument of `{}`",
                        p.name.name, name.name
                    ),
                );
            } else if self.states.contains_key(&p.name.name)
                || self.randoms.contains_key(&p.name.name)
            {
                self.error(
                    p.name.span.clone(),
                    format!(
                        "`{}` is already defined; choose another argument name",
                        p.name.name
                    ),
                );
            }
            let from = match p.from.as_slice() {
                [
                    Source {
                        kind: SourceKind::Ref(from),
                        ..
                    },
                ] => from,
                _ => {
                    let key = (name.name.clone(), p.name.name.clone());
                    let i = self.inline_randoms[&key];
                    checked_params.push((p.name.name.clone(), i));
                    param_types.insert(p.name.name.clone(), self.random_types[i].clone());
                    continue;
                }
            };
            let ty = match self.randoms.get(&from.name) {
                Some(&i) => {
                    checked_params.push((p.name.name.clone(), i));
                    self.random_types[i].clone()
                }
                None => {
                    let msg = if self.states.contains_key(&from.name) {
                        format!(
                            "`{}` is a state; arguments are drawn from `random` definitions, and `one of {}` draws from a state",
                            from.name, from.name
                        )
                    } else {
                        format!("`{}` is not a `random` definition", from.name)
                    };
                    self.error(from.span.clone(), msg);
                    self.fresh()
                }
            };
            param_types.insert(p.name.name.clone(), ty);
        }
        // An operation of a dependency is checked first: the names its `any` slots bind are read by the rest
        // of the action as its arguments are (ADR 0038).
        let mut operation = None;
        let operates = body
            .stmts
            .iter()
            .any(|s| matches!(s.kind, StmtKind::Operation(_)));
        if let Some(op) = body.stmts.iter().find_map(|s| match &s.kind {
            StmtKind::Operation(op) => Some(op),
            _ => None,
        }) {
            // The rest of the action depends on what the operation is, so a mistake in it is the only
            // one reported.
            let (def, binds) = self.operation(op, params, &param_types)?;
            for (n, ty, _) in binds {
                param_types.insert(n, ty);
            }
            operation = Some(def);
        }
        let scope = Scope {
            params: &param_types,
            bindings: None,
            states: true,
            context: "",
        };

        let what = "an action";
        let mut request = None;
        let mut close: Option<(&Expr, Closing)> = None;
        let mut advance: Option<&Expr> = None;
        let mut stimulus_seen = false;
        let mut rules: Vec<RuleSource> = Vec::new();
        let mut single_expect = false;
        let mut otherwise = false;
        let mut posts: Vec<(&Post, Span)> = Vec::new();
        let mut in_afterwards = false;
        // Effect lines outside the rules (ADR 0021).
        let mut outside_effects: Vec<(&Effect, Span)> = Vec::new();

        for stmt in &body.stmts {
            let span = stmt.span.clone();
            match &stmt.kind {
                StmtKind::Advance(d) => {
                    if stimulus_seen {
                        self.error(span, format!("{what} has exactly one `do` line"));
                    } else if !rules.is_empty() || in_afterwards || !outside_effects.is_empty() {
                        self.error(span, format!("the `do` line comes first in {what}"));
                    } else {
                        let advance_scope = Scope {
                            params: &param_types,
                            bindings: None,
                            states: false,
                            context: "`do clock advance`, which moves time by a duration from the action's arguments",
                        };
                        let ty = self.infer(d, &advance_scope);
                        if !self.unify(&ty, &Ty::Duration) {
                            let found = self.describe(&ty);
                            self.error(
                                d.span.clone(),
                                format!("`do clock advance` moves time by a duration, but this is {found}"),
                            );
                        }
                        if let ExprKind::Duration(0, _) = d.kind {
                            self.error(d.span.clone(), "time moves forward by more than nothing");
                        }
                        self.uses_time = true;
                        advance = Some(d);
                    }
                    stimulus_seen = true;
                }
                StmtKind::Operation(_) => {
                    if stimulus_seen {
                        self.error(span, format!("{what} has exactly one `do` line"));
                    } else if !rules.is_empty() || in_afterwards || !outside_effects.is_empty() {
                        self.error(span, format!("the `do` line comes first in {what}"));
                    }
                    stimulus_seen = true;
                }
                StmtKind::Close(protocol, h, closing) => {
                    let line = format!("`do {} {}`", protocol.name, closing.word());
                    if stimulus_seen {
                        self.error(span, format!("{what} has exactly one `do` line"));
                    } else if !rules.is_empty() || in_afterwards {
                        self.error(span, format!("the `do` line comes first in {what}"));
                    } else {
                        let context = format!(
                            "{line}, which names a subscription from the action's arguments"
                        );
                        let request_scope = Scope {
                            params: &param_types,
                            bindings: None,
                            states: false,
                            context: &context,
                        };
                        let ty = self.infer(h, &request_scope);
                        if !self.unify(&ty, &Ty::Handle) {
                            let found = self.describe(&ty);
                            self.error(
                                h.span.clone(),
                                format!("{line} ends a subscription, but this is {found}"),
                            );
                        }
                        close = Some((h, *closing));
                    }
                    stimulus_seen = true;
                }
                StmtKind::Request(r) => {
                    if stimulus_seen {
                        self.error(span, format!("{what} has exactly one `do` line"));
                    } else if !rules.is_empty() || in_afterwards {
                        self.error(span, format!("the `do` line comes first in {what}"));
                    } else {
                        let request_scope = Scope {
                            params: &param_types,
                            bindings: None,
                            states: false,
                            context: "a request, which is built from the action's arguments",
                        };
                        request = self.request(r, &request_scope, &name.name);
                    }
                    stimulus_seen = true;
                }
                StmtKind::Expect(_) | StmtKind::When(..) | StmtKind::Otherwise(_) => {
                    if in_afterwards {
                        self.error(
                            span.clone(),
                            "expectations come before the `afterwards` lines",
                        );
                    }
                    match &stmt.kind {
                        StmtKind::Expect(e) => {
                            if single_expect {
                                self.error(
                                    span.clone(),
                                    format!("{what} has one `expect response`; combine the fields after its `with`"),
                                );
                            } else if !rules.is_empty() {
                                self.error(
                                    span.clone(),
                                    "use either one `expect response` or `when` rules with an `otherwise`, not both",
                                );
                            }
                            single_expect = true;
                            rules.push(RuleSource {
                                when: None,
                                written: None,
                                expect: e,
                                effects: Vec::new(),
                                posts: Vec::new(),
                                group: rules.len(),
                            });
                        }
                        StmtKind::When(cond, outcome) => {
                            if single_expect {
                                self.error(
                                    span.clone(),
                                    "use either one `expect response` or `when` rules with an `otherwise`, not both",
                                );
                            } else if otherwise {
                                self.error(span.clone(), "`otherwise` must be the last rule");
                            }
                            let group = rules.last().map_or(0, |r: &RuleSource| r.group + 1);
                            for (expect, effects, posts) in self.outcome(outcome, &span) {
                                rules.push(RuleSource {
                                    when: Some(cond),
                                    written: Some(span.clone()),
                                    expect,
                                    effects,
                                    posts,
                                    group,
                                });
                            }
                        }
                        StmtKind::Otherwise(outcome) => {
                            if single_expect || rules.is_empty() {
                                self.error(
                                    span.clone(),
                                    "`otherwise` needs `when` rules before it; without them, write a plain `expect response`",
                                );
                            } else if otherwise {
                                self.error(span.clone(), "there is already an `otherwise` rule");
                            }
                            otherwise = true;
                            let group = rules.last().map_or(0, |r: &RuleSource| r.group + 1);
                            for (expect, effects, posts) in self.outcome(outcome, &span) {
                                rules.push(RuleSource {
                                    when: None,
                                    written: None,
                                    expect,
                                    effects,
                                    posts,
                                    group,
                                });
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                StmtKind::Effect(e) => {
                    if in_afterwards {
                        self.error(
                            span.clone(),
                            "expectations come before the `afterwards` lines",
                        );
                    }
                    outside_effects.push((&**e, span));
                }
                StmtKind::Afterwards(p) => {
                    in_afterwards = true;
                    posts.push((p, span));
                }
                StmtKind::ForEach(..) => unreachable!("`for each` blocks are expanded"),
                StmtKind::Let(..) => unreachable!("names are expanded before checking (ADR 0054)"),
                StmtKind::Alternatives(_) => self.error(
                    span.clone(),
                    "alternative outcomes, `{ … } or { … }`, go in a rule's block",
                ),
            }
        }

        if body
            .stmts
            .iter()
            .any(|s| matches!(s.kind, StmtKind::Advance(_)))
        {
            return self.clock_action(name, checked_params, advance, body, errors_before);
        }
        let has_request = body.stmts.iter().any(|s| {
            matches!(
                s.kind,
                StmtKind::Request(_) | StmtKind::Close(..) | StmtKind::Operation(_)
            )
        });
        let closes = body.stmts.iter().find_map(|s| match &s.kind {
            StmtKind::Close(protocol, _, closing) => {
                Some(format!("`do {} {}`", protocol.name, closing.word()))
            }
            _ => None,
        });
        if !has_request && !outside_effects.is_empty() {
            self.error(
                outside_effects[0].1.clone(),
                format!(
                    "`{}` sends no request, so it has no effects to expect",
                    name.name
                ),
            );
        }
        if request.is_none() && !has_request {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` has no `do` line; {what} starts with the one thing it does, such as `do http GET \"/\" to {}.{}` or `do clock advance delay`",
                    name.name,
                    self.example_port().0,
                    self.example_port().1,
                ),
            );
        }
        if let Some(line) = closes {
            // Closing gets no response, only effects (ADR 0034).
            if !rules.is_empty() {
                let span = body
                    .stmts
                    .iter()
                    .find(|s| {
                        matches!(
                            s.kind,
                            StmtKind::Expect(_) | StmtKind::When(..) | StmtKind::Otherwise(_)
                        )
                    })
                    .map_or(name.span.clone(), |s| s.span.clone());
                self.error(
                    span,
                    format!(
                        "{line} gets no response to expect; an action that closes a subscription has only effect lines and `afterwards` lines"
                    ),
                );
            }
        } else if rules.is_empty() {
            // An operation of a dependency need not expect anything of its result (ADR 0038).
            if !operates
                && !body.stmts.iter().any(|s| {
                    matches!(
                        s.kind,
                        StmtKind::Expect(_) | StmtKind::When(..) | StmtKind::Otherwise(_)
                    )
                })
            {
                self.error(
                    name.span.clone(),
                    format!(
                        "`{}` has no expectation; add an `expect response` line",
                        name.name
                    ),
                );
            }
        } else if !single_expect && !otherwise {
            let last = body
                .stmts
                .iter()
                .rev()
                .find(|s| matches!(s.kind, StmtKind::When(..)))
                .map_or(name.span.clone(), |s| s.span.clone());
            self.error(
                last,
                "the `when` rules need an `otherwise` rule at the end, for the cases no `when` covers",
            );
        }

        // Lines after the rules apply whatever rule matched. They see a rule's bindings only when there is
        // one rule, a single `expect`.
        let mut action_updates = Vec::new();
        if !single_expect {
            for (p, span) in &posts {
                if let Some(u) = self.afterwards(p, &scope) {
                    action_updates.push((u, span.clone()));
                }
            }
            self.contradictions(&[], &action_updates);
        }

        // With one `expect`, the effect lines are that rule's. With `when` rules, those outside the rules apply
        // whatever rule matched, and so cannot bind values for a rule's `afterwards` lines.
        let mut action_effects = Vec::new();
        let mut call_bound: Vec<(String, Ty, Span)> = Vec::new();
        if single_expect {
            if let Some(r) = rules.first_mut() {
                r.effects.extend(outside_effects.iter().map(|(e, _)| *e));
            }
        } else {
            for (e, span) in &outside_effects {
                let mut bound = Vec::new();
                // A call to a dependency imitated from a specification, whether or not its line is right.
                let call = matches!(
                    &e.kind,
                    EffectKind::Http { destination: Some(d), .. }
                        if matches!(&d.kind, ExprKind::Read(dep, _) if self.spec_deps.contains_key(&dep.name))
                );
                if let Some(def) = self.effect(e, &scope, &param_types, &mut bound) {
                    action_effects.push(def);
                }
                // A call to a dependency is answered before the service responds, so the rules may test
                // what its line binds (ADR 0031).
                if !bound.is_empty() && !call {
                    self.error(
                        span.clone(),
                        "an effect line outside the `when` rules applies to every rule, so it cannot bind a value with `any`; move it into the rules that use the value",
                    );
                }
                let own: BTreeMap<String, Ty> = bound
                    .iter()
                    .map(|(n, t, _)| (n.clone(), t.clone()))
                    .collect();
                let own_scope = Scope {
                    params: &param_types,
                    bindings: Some(&own),
                    states: true,
                    context: "",
                };
                if e.each.is_none() {
                    if let Some(w) = &e.where_ {
                        self.condition(w, &own_scope, "`where`");
                    }
                    if let Some(d) = &e.within {
                        self.duration(d, &scope);
                    }
                }
                if call {
                    call_bound.extend(bound);
                }
            }
        }
        let mut param_types = param_types.clone();
        for (n, ty, _) in &call_bound {
            param_types.insert(n.clone(), ty.clone());
        }
        let scope = Scope {
            params: &param_types,
            bindings: None,
            states: true,
            context: "",
        };

        // The response's fields are the protocol's (ADR 0032). The parser rejects unknown protocols.
        let protocol = body
            .stmts
            .iter()
            .find_map(|s| match &s.kind {
                StmtKind::Request(r) => Some(r.protocol.name.as_str()),
                _ => None,
            })
            .unwrap_or("http");
        let decl = protocol::adapter(protocol)
            .expect("parsed: a known protocol")
            .declaration();
        // A request that opens a session has the opening's fields instead of a response, and its shapes are
        // those of its events (ADR 0034).
        let opens = request.as_ref().is_some_and(|(r, _)| r.opens);
        let opening;
        let decl = match &decl.session {
            Some(session) if opens => {
                opening = Declaration {
                    response_fields: session.opening_fields.clone(),
                    ..decl.clone()
                };
                &opening
            }
            _ => decl,
        };
        // An operation's result fields are its imitation's (ADR 0038).
        let operation_decl;
        let decl = match &operation {
            Some(op) => {
                operation_decl = operation_declaration(op);
                &operation_decl
            }
            None => decl,
        };
        let mut shapes: Vec<(String, Shape)> = request
            .as_ref()
            .map(|(_, shapes): &(RequestDef, Vec<(String, Shape)>)| shapes.clone())
            .unwrap_or_default();
        if opens {
            self.session_shapes.push(std::mem::take(&mut shapes));
        }
        let mut checked_rules = Vec::new();
        for r in &rules {
            if let Some(cond) = r.when {
                let ty = self.infer(cond, &scope);
                if !self.unify(&ty, &Ty::Bool) {
                    let found = self.describe(&ty);
                    self.error(
                        cond.span.clone(),
                        format!("a `when` condition must be true or false; this is {found}"),
                    );
                }
            }
            let mut bound: Vec<(String, Ty, Span)> = Vec::new();
            // The rule's calls to dependencies imitated from a specification come first: they were answered
            // before the service responded, so the response and the rule's other lines may use what they
            // bind (ADR 0031).
            self.used.clear();
            let is_call = |e: &&&Effect| {
                matches!(
                    &e.kind,
                    EffectKind::Http { destination: Some(d), .. }
                        if matches!(&d.kind, ExprKind::Read(dep, _) if self.spec_deps.contains_key(&dep.name))
                )
            };
            let (calls, others): (Vec<&Effect>, Vec<&Effect>) =
                r.effects.iter().copied().partition(|e| is_call(&e));
            let mut call_defs = Vec::new();
            let mut call_wheres = Vec::new();
            for e in &calls {
                let names: BTreeMap<String, Ty> = bound
                    .iter()
                    .map(|(n, t, _)| (n.clone(), t.clone()))
                    .collect();
                let call_scope = Scope {
                    params: &param_types,
                    bindings: Some(&names),
                    states: true,
                    context: "",
                };
                let start = bound.len();
                if let Some(def) = self.effect(e, &call_scope, &param_types, &mut bound) {
                    call_defs.push(def);
                }
                if let Some(w) = &e.where_ {
                    call_wheres.push((w, start..bound.len()));
                }
            }
            for (w, range) in call_wheres {
                let names: BTreeMap<String, Ty> = bound[..range.end]
                    .iter()
                    .map(|(n, t, _)| (n.clone(), t.clone()))
                    .collect();
                let where_scope = Scope {
                    params: &param_types,
                    bindings: Some(&names),
                    states: true,
                    context: "",
                };
                self.condition(w, &where_scope, "`where`");
            }
            let called: BTreeMap<String, Ty> = bound
                .iter()
                .map(|(n, t, _)| (n.clone(), t.clone()))
                .collect();
            let expect_scope = Scope {
                params: &param_types,
                bindings: Some(&called),
                states: true,
                context: "",
            };
            let mut fields = self.expect(decl, r.expect, &expect_scope, &param_types, &mut bound);
            for (field, value) in &fields {
                if let Some((_, shape)) = shapes.iter().find(|(f, _)| f == field) {
                    self.shape(value, shape, field);
                }
            }
            // A field left out is expected to have the value its protocol declares, if it declares one.
            for f in &decl.response_fields {
                if let Some(v) = &f.left_out
                    && !fields.iter().any(|(n, _)| *n == f.name)
                {
                    fields.push((f.name.clone(), json_expr(v)));
                }
            }
            // Without an acknowledgement, the line that binds a session's handle says how long it may take to
            // come into effect, which is how long the framework waits for it (ADR 0034).
            if let Some(session) = protocol::adapter(protocol)
                .expect("parsed: a known protocol")
                .declaration()
                .session
                .as_ref()
                && opens
                && !session.acknowledged
                && r.expect.within.is_none()
                && let Some((field, _)) = r
                    .expect
                    .fields
                    .iter()
                    .find(|(f, _)| f.name == session.handle)
            {
                self.error(
                    field.span.clone(),
                    format!(
                        "nothing acknowledges a {0}, so this line says how long it may take to come into effect, such as `expect response within 100ms with {0} new s`",
                        session.handle
                    ),
                );
            }
            let response_bindings = bound.len();
            // What the imitation picks in the targets of the `afterwards` lines, which the rule's other lines
            // may name (ADR 0031).
            let (picks, posts_read) = self.picks(&r.posts);
            let mut response_types: BTreeMap<String, Ty> = bound
                .iter()
                .map(|(n, t, _)| (n.clone(), t.clone()))
                .collect();
            response_types.extend(picks.iter().map(|(n, t, _)| (n.clone(), t.clone())));
            let effect_scope = Scope {
                params: &param_types,
                bindings: Some(&response_types),
                states: true,
                context: "",
            };
            let mut effects = call_defs;
            let mut effect_wheres = Vec::new();
            for e in &others {
                let start = bound.len();
                if let Some(def) = self.effect(e, &effect_scope, &param_types, &mut bound) {
                    effects.push(def);
                }
                if let Some(w) = &e.where_
                    && e.each.is_none()
                {
                    effect_wheres.push((w, start..bound.len()));
                }
            }
            let names = |range: std::ops::Range<usize>| -> BTreeMap<String, Ty> {
                bound[..response_bindings]
                    .iter()
                    .chain(&bound[range])
                    .map(|(n, t, _)| (n.clone(), t.clone()))
                    .collect()
            };
            // A `where` sees the response's bindings and its own line's, which are what has been matched when
            // it is evaluated.
            let response_names = names(0..0);
            if let Some(w) = &r.expect.where_ {
                let where_scope = Scope {
                    params: &param_types,
                    bindings: Some(&response_names),
                    states: true,
                    context: "",
                };
                self.condition(w, &where_scope, "`where`");
            }
            for (w, range) in effect_wheres {
                let own = names(range);
                let where_scope = Scope {
                    params: &param_types,
                    bindings: Some(&own),
                    states: true,
                    context: "",
                };
                self.condition(w, &where_scope, "`where`");
            }
            // A bound sees the response's bindings, like a `where`. An effect line's bound does not see its
            // own line's: it says how long to wait for the line to match, so it is needed before it has.
            let response_scope = Scope {
                params: &param_types,
                bindings: Some(&response_names),
                states: true,
                context: "",
            };
            if let Some(d) = &r.expect.within {
                self.duration(d, &response_scope);
            }
            for e in &r.effects {
                if let Some(d) = &e.within
                    && e.each.is_none()
                {
                    self.duration(d, &response_scope);
                }
            }
            let within_reads_response = r
                .expect
                .within
                .as_ref()
                .is_some_and(|d| mentions(d, &response_names));
            if opens
                && within_reads_response
                && let Some(d) = &r.expect.within
            {
                self.error(
                    d.span.clone(),
                    "this bound is how long to wait for the subscription, so it cannot read what the opening binds",
                );
            }
            let mut bindings: BTreeMap<String, Ty> = bound
                .iter()
                .map(|(n, t, _)| (n.clone(), t.clone()))
                .collect();
            bindings.extend(picks.iter().map(|(n, t, _)| (n.clone(), t.clone())));
            let rule_scope = Scope {
                params: &param_types,
                bindings: Some(&bindings),
                states: true,
                context: "",
            };
            for (_, _, condition) in &picks {
                if let Some(c) = condition {
                    self.condition(c, &rule_scope, "`where`");
                }
            }
            let mut updates = Vec::new();
            for (p, span) in &posts_read {
                if let Some(u) = self.afterwards(p, &rule_scope) {
                    updates.push((u, span.clone()));
                }
            }
            if single_expect {
                for (p, span) in &posts {
                    if let Some(u) = self.afterwards(p, &rule_scope) {
                        action_updates.push((u, span.clone()));
                    }
                }
                self.contradictions(&[], &action_updates);
            } else {
                self.contradictions(&action_updates, &updates);
            }
            for (n, _, span) in &bound {
                if !self.used.contains(n) {
                    self.error(
                        span.clone(),
                        format!(
                            "`{n}` is bound but never used; use it in `where` or an `afterwards` line, or write the value it must have"
                        ),
                    );
                }
            }
            let rule_index = checked_rules.len();
            for (i, (_, ty, span)) in bound.iter().enumerate() {
                self.pending.push(PendingBinding {
                    action: name.name.clone(),
                    rule: rule_index,
                    binding: i,
                    ty: ty.clone(),
                    span: span.clone(),
                });
            }
            checked_rules.push(Rule {
                when: r.when.cloned(),
                written: r.written.clone(),
                fields,
                within: r.expect.within.clone(),
                within_reads_response,
                where_: r.expect.where_.clone(),
                bindings: bound
                    .iter()
                    .map(|(n, _, _)| (n.clone(), Scalar::Any))
                    .collect(),
                updates: updates.into_iter().map(|(u, _)| u).collect(),
                effects,
                response_bindings,
                group: r.group,
                picks: picks
                    .into_iter()
                    .map(|(n, _, c)| Pick {
                        name: n,
                        condition: c,
                    })
                    .collect(),
            });
        }

        if self.errors.len() > errors_before {
            return None;
        }
        if close.is_some() || (operation.is_some() && checked_rules.is_empty()) {
            return Some(ActionDef {
                name: name.name.clone(),
                span: name.span.clone(),
                params: checked_params,
                request: None,
                close: close.map(|(h, _)| h.clone()),
                disconnects: close.is_some_and(|(_, c)| c == Closing::Disconnect),
                operation,
                rules: vec![Rule {
                    when: None,
                    written: None,
                    fields: Vec::new(),
                    within: None,
                    within_reads_response: false,
                    where_: None,
                    bindings: Vec::new(),
                    updates: Vec::new(),
                    effects: Vec::new(),
                    response_bindings: 0,
                    group: 0,
                    picks: Vec::new(),
                }],
                updates: action_updates.into_iter().map(|(u, _)| u).collect(),
                effects: action_effects,
                call_bindings: Vec::new(),
                reaction: None,
            });
        }
        let request = match (request, &operation) {
            (Some((r, _)), _) => Some(r),
            (None, Some(_)) => None,
            (None, None) => return None,
        };
        Some(ActionDef {
            name: name.name.clone(),
            span: name.span.clone(),
            params: checked_params,
            request,
            close: None,
            disconnects: false,
            operation,
            rules: checked_rules,
            updates: action_updates.into_iter().map(|(u, _)| u).collect(),
            effects: action_effects,
            call_bindings: call_bound.into_iter().map(|(n, _, _)| n).collect(),
            reaction: None,
        })
    }

    /// The lines of `body` with each `for each` block replaced by the lines it holds, each with the block's
    /// `for each` (ADR 0040): an effect line stands for one line for each element, and an `afterwards` line
    /// for one update for each.
    fn expand(&mut self, body: &Block) -> Block {
        let mut stmts = Vec::new();
        for stmt in &body.stmts {
            let kind = match &stmt.kind {
                StmtKind::ForEach(each, inner) => {
                    for s in &inner.stmts {
                        let kind = match &s.kind {
                            StmtKind::Effect(e) => StmtKind::Effect(Box::new(Effect {
                                each: Some(Box::new(each.clone())),
                                ..(**e).clone()
                            })),
                            StmtKind::Afterwards(Post::Becomes(t, v)) => StmtKind::Afterwards(
                                Post::BecomesEach(t.clone(), v.clone(), Box::new(each.clone())),
                            ),
                            StmtKind::Afterwards(_) => {
                                self.error(
                                    s.span.clone(),
                                    "an `afterwards` line in a `for each` block says what a part of a state becomes for each element, such as `afterwards stock[k] becomes …`",
                                );
                                continue;
                            }
                            StmtKind::Expect(_) => {
                                self.error(
                                    s.span.clone(),
                                    "an action has one `expect response`, so it is not repeated; a condition on every element is written `all(<condition> for each k in x)`",
                                );
                                continue;
                            }
                            _ => {
                                self.error(
                                    s.span.clone(),
                                    "a `for each` block holds effect lines and `afterwards` lines",
                                );
                                continue;
                            }
                        };
                        stmts.push(Stmt {
                            comments: s.comments.clone(),
                            kind,
                            span: s.span.clone(),
                        });
                    }
                    continue;
                }
                StmtKind::When(c, Outcome::Block(b)) => {
                    StmtKind::When(c.clone(), Outcome::Block(self.expand(b)))
                }
                StmtKind::Otherwise(Outcome::Block(b)) => {
                    StmtKind::Otherwise(Outcome::Block(self.expand(b)))
                }
                StmtKind::When(c, Outcome::Alternatives(bs)) => StmtKind::When(
                    c.clone(),
                    Outcome::Alternatives(bs.iter().map(|b| self.expand(b)).collect()),
                ),
                StmtKind::Otherwise(Outcome::Alternatives(bs)) => StmtKind::Otherwise(
                    Outcome::Alternatives(bs.iter().map(|b| self.expand(b)).collect()),
                ),
                StmtKind::Alternatives(bs) => {
                    StmtKind::Alternatives(bs.iter().map(|b| self.expand(b)).collect())
                }
                other => other.clone(),
            };
            stmts.push(Stmt {
                comments: stmt.comments.clone(),
                kind,
                span: stmt.span.clone(),
            });
        }
        Block {
            stmts,
            trailing: body.trailing.clone(),
        }
    }

    /// An action that moves time, with `do clock advance` (ADR 0039). It changes only the environment: a
    /// change to the model without a request would make the model disagree with the service unseen.
    fn clock_action(
        &mut self,
        name: &Ident,
        params: Vec<(String, usize)>,
        advance: Option<&Expr>,
        body: &Block,
        errors_before: usize,
    ) -> Option<ActionDef> {
        for stmt in &body.stmts {
            if !matches!(stmt.kind, StmtKind::Advance(_)) {
                self.error(
                    stmt.span.clone(),
                    format!(
                        "`{}` moves time, which the service does not answer and the model does not change by; its only line is `do clock advance`",
                        name.name
                    ),
                );
            }
        }
        let updates: Vec<(Update, Span)> = advance
            .map(|d| {
                let now = Expr {
                    kind: ExprKind::Name(NOW.into()),
                    span: d.span.clone(),
                };
                let later = Expr {
                    kind: ExprKind::Binary(BinOp::Add, Box::new(now), Box::new(d.clone())),
                    span: d.span.clone(),
                };
                (Update::Set(NOW.into(), later), d.span.clone())
            })
            .into_iter()
            .collect();
        self.contradictions(&[], &updates);
        if self.errors.len() > errors_before {
            return None;
        }
        Some(ActionDef {
            name: name.name.clone(),
            span: name.span.clone(),
            params,
            request: None,
            close: None,
            disconnects: false,
            operation: None,
            rules: vec![Rule {
                when: None,
                written: None,
                fields: Vec::new(),
                within: None,
                within_reads_response: false,
                where_: None,
                bindings: Vec::new(),
                updates: Vec::new(),
                effects: Vec::new(),
                response_bindings: 0,
                group: 0,
                picks: Vec::new(),
            }],
            updates: updates.into_iter().map(|(u, _)| u).collect(),
            effects: Vec::new(),
            call_bindings: Vec::new(),
            reaction: None,
        })
    }

    /// The `expect` line, effect lines and `afterwards` lines of a rule's outcome, one set for each of its
    /// alternatives, `{ … } or { … }`, which may be nested (ADR 0031).
    #[allow(clippy::type_complexity)]
    fn outcome<'b>(
        &mut self,
        outcome: &'b Outcome,
        span: &Span,
    ) -> Vec<(&'b Expect, Vec<&'b Effect>, Vec<(&'b Post, Span)>)> {
        let alternatives: Vec<Vec<&'b Stmt>> = match outcome {
            Outcome::Line(e) => return vec![(e, Vec::new(), Vec::new())],
            Outcome::Block(b) => flatten(&b.stmts),
            Outcome::Alternatives(blocks) => {
                blocks.iter().flat_map(|b| flatten(&b.stmts)).collect()
            }
        };
        let mut out = Vec::new();
        for stmts in alternatives {
            let mut expect = None;
            let mut effects = Vec::new();
            let mut posts = Vec::new();
            for stmt in stmts {
                match &stmt.kind {
                    StmtKind::Expect(_) if expect.is_some() => self.error(
                        stmt.span.clone(),
                        "a rule has one `expect response`; combine the fields after its `with`",
                    ),
                    StmtKind::Expect(e) => {
                        if !posts.is_empty() {
                            self.error(
                                stmt.span.clone(),
                                "expectations come before the `afterwards` lines",
                            );
                        }
                        expect = Some(e);
                    }
                    StmtKind::Effect(e) => {
                        // What is owed later may name what the `afterwards` lines picked (ADR 0031).
                        if !posts.is_empty() && e.eventually.is_none() {
                            self.error(
                                stmt.span.clone(),
                                "expectations come before the `afterwards` lines",
                            );
                        }
                        effects.push(&**e);
                    }
                    StmtKind::Afterwards(p) => posts.push((p, stmt.span.clone())),
                    _ => self.error(
                        stmt.span.clone(),
                        "a rule's block holds its `expect` lines, then any `afterwards` lines",
                    ),
                }
            }
            match expect {
                Some(e) => out.push((e, effects, posts)),
                None => self.error(
                    span.clone(),
                    "this rule's block needs an `expect response` line",
                ),
            }
        }
        out
    }

    /// Reports each update in `new` that contradicts an update in `old` or an earlier one in `new`: each part
    /// of the state can be stated once.
    fn contradictions(&mut self, old: &[(Update, Span)], new: &[(Update, Span)]) {
        let key = |u: &Update| match u {
            Update::Set(x, _) => (x.clone(), None),
            Update::Put(x, k, _) | Update::Remove(x, k) | Update::Insert(x, k) => {
                (x.clone(), Some(format::expr(k)))
            }
            Update::PutField(x, k, path, _) => (
                x.clone(),
                Some(format!("{}{}", format::expr(k), path.join("."))),
            ),
            // One line for each element: what it updates depends on the elements.
            Update::Each(_, inner) => (key_state(inner), None),
        };
        fn key_state(u: &Update) -> String {
            match u {
                Update::Set(x, _)
                | Update::Put(x, _, _)
                | Update::PutField(x, _, _, _)
                | Update::Remove(x, _)
                | Update::Insert(x, _) => x.clone(),
                Update::Each(_, inner) => key_state(inner),
            }
        }
        for (i, (u, span)) in new.iter().enumerate() {
            let (state, k) = key(u);
            let clash = old.iter().chain(&new[..i]).any(|(o, _)| {
                let (s, ok) = key(o);
                s == state && (ok.is_none() || k.is_none() || ok == k)
            });
            if clash {
                self.error(
                    span.clone(),
                    format!(
                        "this contradicts an earlier `afterwards` line about `{state}`: each part of the state can be stated once"
                    ),
                );
            }
        }
    }

    /// Checks a `dependency` block (ADR 0038) against its imitation's declaration: the address, the
    /// settings and the resources, each setting a literal of its type.
    fn dependency_block(
        &mut self,
        d: &Dependency,
        imitation_name: &Ident,
        entries: &[BlockEntry],
    ) -> Option<DependencyDef> {
        let name = &d.name;
        self.dependency_name(name);
        let Some(imitation) = crate::imitation::imitation(&imitation_name.name) else {
            self.error(
                imitation_name.span.clone(),
                format!(
                    "unknown imitation `{}`; the imitations are {}",
                    imitation_name.name,
                    crate::imitation::known()
                ),
            );
            return None;
        };
        let decl = imitation.declaration();
        let (host, port, tls) = self.dependency_at(
            d.at.as_ref().expect("parsed with `at`"),
            "\"sqs.test:80\"",
            true,
        )?;
        let mut lines = Vec::new();
        let mut resources = Vec::new();
        // Settings that name another resource of this dependency, checked once all of them are known.
        let mut internal: Vec<(&[&str], String, Span)> = Vec::new();
        for entry in entries {
            match entry {
                BlockEntry::Setting(line) => lines.push(line),
                BlockEntry::Resource(r) => {
                    let Some(kind) = decl.resource(&r.kind.name) else {
                        let kinds: Vec<&str> = decl.resources.iter().map(|k| k.name).collect();
                        self.error(
                            r.kind.span.clone(),
                            format!(
                                "`{}` is neither a setting nor a kind of resource of `{}`; its settings are {}, and its resources {}",
                                r.kind.name,
                                decl.name,
                                protocol::names(decl.settings.iter().map(|s| s.name)),
                                protocol::names(kinds)
                            ),
                        );
                        continue;
                    };
                    if resources
                        .iter()
                        .any(|x: &pbt_imitation::Resource| x.name == r.name.name)
                    {
                        self.error(
                            r.name.span.clone(),
                            format!("`{}` already has a resource `{}`", name.name, r.name.name),
                        );
                        continue;
                    }
                    if let Some(v) = &r.value {
                        self.error(
                            v.span.clone(),
                            format!(
                                "a {} is not given by one value; its settings go in `{{ … }}`",
                                kind.name
                            ),
                        );
                        continue;
                    }
                    let what = format!("the {} `{}`", kind.name, r.name.name);
                    let lines: Vec<&SettingLine> = r.settings.iter().collect();
                    let settings =
                        self.imitation_settings(&kind.settings, &lines, &what, &r.name.span);
                    for line in &lines {
                        if let Some(s) = kind.settings.iter().find(|s| s.name == line.name.name)
                            && let pbt_imitation::Type::Resource(of) = s.ty
                            && let ExprKind::Name(n) = &line.value.kind
                        {
                            internal.push((of, n.clone(), line.value.span.clone()));
                        }
                    }
                    resources.push(pbt_imitation::Resource {
                        kind: kind.name.to_string(),
                        name: r.name.name.clone(),
                        settings,
                    });
                }
            }
        }
        for (kinds, named, span) in internal {
            if !resources.iter().any(|r: &pbt_imitation::Resource| {
                kinds.contains(&r.kind.as_str()) && r.name == named
            }) {
                let known = protocol::names(
                    resources
                        .iter()
                        .filter(|r| kinds.contains(&r.kind.as_str()))
                        .map(|r| r.name.as_str()),
                );
                let kind = kinds.join(" or ");
                let many = kinds
                    .iter()
                    .map(|k| plural(k))
                    .collect::<Vec<_>>()
                    .join(" and ");
                self.error(
                    span,
                    format!(
                        "`{named}` is not a {kind} of `{}`; its {many} are {known}",
                        name.name,
                    ),
                );
                return None;
            }
        }
        let what = format!("`{}`", decl.name);
        let settings = self.imitation_settings(&decl.settings, &lines, &what, &name.span);
        // The imitation checks what the declaration cannot say, such as a FIFO queue's name.
        let at = pbt_imitation::At {
            host: host.clone(),
            port,
            secure: tls,
        };
        if let Err(e) = imitation.create(&at, &settings, &resources) {
            self.error(name.span.clone(), e);
            return None;
        }
        Some(DependencyDef {
            name: name.name.clone(),
            imitation: decl.name.to_string(),
            host,
            port,
            tls,
            settings,
            resources,
            spec: None,
            live: None,
        })
    }

    /// Reports a dependency's name that `do` gives a meaning of its own.
    fn dependency_name(&mut self, name: &Ident) {
        if protocol::adapter(&name.name).is_some()
            || ["close", "disconnect", "clock"].contains(&name.name.as_str())
        {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` follows `do` with a meaning of its own; choose another name for the dependency",
                    name.name
                ),
            );
        }
    }

    /// The host and port after a dependency's `at`, a literal `"<host>:<port>"`, and for an imitation
    /// (`tls`), `"https://<host>[:<port>]"`, served over TLS (ADR 0049): whether it is.
    fn dependency_at(
        &mut self,
        at: &Expr,
        example: &str,
        tls: bool,
    ) -> Option<(String, u16, bool)> {
        let text = match &at.kind {
            ExprKind::Str(parts) => match parts.as_slice() {
                [StrPart::Lit(s)] => Some(s.as_str()),
                _ => None,
            },
            _ => None,
        };
        let host_port = |s: &str, default: Option<u16>| {
            let (h, p) = match s.rsplit_once(':') {
                Some((h, p)) => (h, p.parse::<u16>().ok().filter(|p| *p > 0)?),
                None => (s, default?),
            };
            (!h.is_empty() && !h.contains('/')).then(|| (h.to_string(), p))
        };
        let parsed = text.and_then(|s| match s.strip_prefix("https://") {
            Some(rest) => host_port(rest.strip_suffix('/').unwrap_or(rest), Some(443))
                .map(|(h, p)| (h, p, true)),
            None => host_port(s, None).map(|(h, p)| (h, p, false)),
        });
        match parsed {
            Some((_, _, true)) if !tls => {
                self.error(
                    at.span.clone(),
                    format!(
                        "a dependency run from its image is reached at `\"<host>:<port>\"`, such as `{example}`; only an imitation is served at an `https://` address (ADR 0049)"
                    ),
                );
                None
            }
            Some(p) => Some(p),
            None => {
                let https = if tls {
                    " or `\"https://<host>\"`, served over TLS"
                } else {
                    ""
                };
                self.error(
                    at.span.clone(),
                    format!(
                        "the service reaches a dependency at `\"<host>:<port>\"`{https}, such as `{example}`"
                    ),
                );
                None
            }
        }
    }

    /// Checks a dependency run from its own image (ADR 0045): the image, the address, the entries that say
    /// what runs, and its `setup`.
    fn run_block(
        &mut self,
        d: &Dependency,
        image: &Expr,
        entries: &[ServiceEntry],
        setups: &[Setup],
    ) -> Option<RunDef> {
        let name = &d.name;
        self.dependency_name(name);
        let image = self.literal(image, "the image", "\"amazon/dynamodb-local\"");
        if image.as_deref() == Some("") {
            self.error(d.name.span.clone(), "the image cannot be empty");
        }
        let at = self
            .dependency_at(
                d.at.as_ref().expect("parsed with `at`"),
                "\"dynamodb.test:8000\"",
                false,
            )
            .map(|(host, port, _)| (host, port));
        let mut config = ServiceConfig::new(&name.name);
        self.runs_entries(entries, &mut config, "dependency");
        let mut outputs: Vec<String> = Vec::new();
        let setups: Vec<SetupDef> = setups.iter().map(|s| {
            let mut config = ServiceConfig::new(&name.name);
            self.runs_entries(&s.entries, &mut config, "setup");
            let before = outputs.len();
            for o in &s.outputs {
                if outputs.contains(&o.name.name) {
                    self.error(
                        o.name.span.clone(),
                        format!("there is already an output `{}`", o.name.name),
                    );
                    continue;
                }
                outputs.push(o.name.name.clone());
            }
            if config.image.is_empty() && config.command.is_none() {
                self.error(
                    s.span.clone(),
                    "a setup without an `image` runs `command` on the host, and needs one, such as `command = [\"./setup.sh\", \"http://{dynamodb}\"]`",
                );
            }
            if config.memory_limit.is_some() && config.image.is_empty() {
                self.error(
                    s.span.clone(),
                    "a setup on the host has no `memory_limit`; only one in a VM, with an `image`, does",
                );
            }
            SetupDef {
                config,
                outputs: outputs[before..].to_vec(),
            }
        }).collect();
        let (host, port) = at?;
        config.image = image?;
        Some(RunDef {
            config,
            host,
            port,
            setups,
        })
    }

    /// Checks every setting that names a resource of another dependency or a function (ADR 0047), now that
    /// every dependency and service is known.
    fn check_references(&mut self) {
        use pbt_imitation::Type;
        for (ty, named, span) in std::mem::take(&mut self.references) {
            match ty {
                Type::Reference { imitation, kind } => {
                    let (d, r) = named
                        .split_once('.')
                        .expect("written `<dependency>.<resource>`");
                    let Some(def) = self.dependencies.iter().find(|x| x.name == d) else {
                        if !self.dependency_names.iter().any(|n| n == d) {
                            let known =
                                protocol::names(self.dependency_names.iter().map(String::as_str));
                            self.error(
                                span,
                                format!("`{d}` is not a dependency; the dependencies are {known}"),
                            );
                        }
                        continue;
                    };
                    if def.imitation != imitation {
                        let message = format!(
                            "this names a {kind} of a dependency imitated by `{imitation}`, but `{d}` is imitated by `{}`",
                            def.imitation
                        );
                        self.error(span, message);
                    } else if !def.resources.iter().any(|x| x.kind == kind && x.name == r) {
                        let known = protocol::names(
                            def.resources
                                .iter()
                                .filter(|x| x.kind == kind)
                                .map(|x| x.name.as_str()),
                        );
                        self.error(
                            span,
                            format!(
                                "`{r}` is not a {kind} of `{d}`; its {} are {known}",
                                plural(kind)
                            ),
                        );
                    }
                }
                Type::Function if !self.functions.contains(&named) => {
                    let message = if self.services.iter().any(|(n, _)| *n == named) {
                        format!(
                            "`{named}` runs on `server`; only a function, a service on `lambda`, is invoked by a target"
                        )
                    } else {
                        format!("`{named}` is not a service")
                    };
                    self.error(span, message);
                }
                _ => {}
            }
        }
    }

    /// The settings `lines` give, each a literal of its declared type, and the defaults of those they do
    /// not. `what` names their owner, which `span` points at, for messages.
    fn imitation_settings(
        &mut self,
        declared: &[pbt_imitation::Setting],
        lines: &[&SettingLine],
        what: &str,
        span: &Span,
    ) -> Vec<(String, pbt_imitation::Val)> {
        use pbt_imitation::{Type, Val};
        let mut out: Vec<(String, Val)> = Vec::new();
        for line in lines {
            let key = &line.name.name;
            let Some(setting) = declared.iter().find(|s| s.name == key) else {
                self.error(
                    line.name.span.clone(),
                    format!(
                        "`{key}` is not a setting of {what}; its settings are {}",
                        protocol::names(declared.iter().map(|s| s.name))
                    ),
                );
                continue;
            };
            if out.iter().any(|(n, _)| n == key) {
                self.error(line.name.span.clone(), format!("`{key}` is given twice"));
                continue;
            }
            let value = match (setting.ty, &line.value.kind) {
                (Type::Json, _) => literal_json(&line.value),
                (Type::Text, ExprKind::Raw { text, .. }) => Some(Val::Text(text.clone())),
                (Type::Reference { .. }, ExprKind::Read(d, r)) => {
                    let named = format!("{}.{}", d.name, r.name);
                    self.references
                        .push((setting.ty, named.clone(), line.value.span.clone()));
                    Some(Val::Text(named))
                }
                (Type::Function, ExprKind::Name(n)) => {
                    self.references
                        .push((setting.ty, n.clone(), line.value.span.clone()));
                    Some(Val::Text(n.clone()))
                }
                // Checked against the dependency's resources once its block is.
                (Type::Resource(_), ExprKind::Name(n)) => Some(Val::Text(n.clone())),
                (Type::Bool, ExprKind::Bool(b)) => Some(Val::Bool(*b)),
                (Type::Integer, ExprKind::Num(n)) => Some(Val::Int(*n)),
                (Type::Duration, ExprKind::Duration(n, unit)) => {
                    Some(Val::Duration((*n * unit.millis()) as i64))
                }
                (Type::Text, ExprKind::Str(parts)) => match parts.as_slice() {
                    [StrPart::Lit(s)] => Some(Val::Text(s.clone())),
                    [] => Some(Val::Text(String::new())),
                    _ => None,
                },
                _ => None,
            };
            let Some(value) = value else {
                let want = match setting.ty {
                    Type::Bool => "`true` or `false`".to_string(),
                    Type::Integer => "an integer".to_string(),
                    Type::Duration => "a duration, such as `30s`".to_string(),
                    Type::Json => "a JSON value written out, without names or `{…}`".to_string(),
                    Type::Reference { kind, .. } => {
                        format!("a {kind} of a dependency, such as `sqs.inbox`")
                    }
                    Type::Function => {
                        "a service on `lambda`, by its name, such as `loyalty`".to_string()
                    }
                    Type::Resource(kinds) => {
                        format!("a {} of this dependency, by its name", kinds.join(" or "))
                    }
                    _ => "text, without `{…}`".to_string(),
                };
                self.error(line.value.span.clone(), format!("`{key}` is {want}"));
                continue;
            };
            out.push((key.clone(), value));
        }
        for setting in declared {
            if out.iter().any(|(n, _)| n == setting.name) {
                continue;
            }
            match &setting.default {
                Some(v) => out.push((setting.name.to_string(), v.clone())),
                None if setting.required => {
                    self.error(span.clone(), format!("{what} needs `{} = …`", setting.name))
                }
                None => {}
            }
        }
        out
    }

    /// The type a value of an imitation's type has in the model.
    fn imitation_type(&mut self, ty: pbt_imitation::Type) -> Ty {
        use pbt_imitation::Type;
        match ty {
            Type::Bool => Ty::Bool,
            Type::Integer => Ty::Num,
            Type::Text => Ty::Text,
            Type::Duration => Ty::Duration,
            Type::Handle => Ty::Handle,
            Type::Body | Type::Json => self.fresh(),
            Type::Reference { .. } | Type::Function | Type::Resource(_) => Ty::Text,
        }
    }

    /// Checks a value given for a slot or a field of an imitation's type `ty`, named `what`.
    fn imitation_value(&mut self, ty: pbt_imitation::Type, e: &Expr, scope: &Scope, what: &str) {
        let found = self.infer(e, scope);
        if ty == pbt_imitation::Type::Body {
            // Text is sent as it is, anything else as JSON; neither a time nor a handle has a form of its own.
            self.wire(found, e);
            return;
        }
        let want = self.imitation_type(ty);
        if !self.unify(&found, &want) {
            let (want, found) = (self.describe(&want), self.describe(&found));
            self.error(
                e.span.clone(),
                format!("{what} is {want}, but this is {found}"),
            );
        }
    }

    /// Checks a field of an effect line about an imitated dependency, of the imitation's type `ty`, named
    /// `what`. Its fields are patterns, as every effect line's are (ADR 0038, 0040, 0053): `any`, which binds
    /// for the rule, a JSON pattern for a body or a JSON value, text with `{any …}`, or the value it must have.
    fn imitation_pattern(
        &mut self,
        ty: pbt_imitation::Type,
        e: &Expr,
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
        what: &str,
    ) {
        use pbt_imitation::Type;
        match &e.kind {
            ExprKind::Any(..) => self.json(e, scope, Some(bound)),
            _ if matches!(ty, Type::Body | Type::Json) && is_json(e) => {
                self.json(e, scope, Some(bound));
            }
            _ if matches!(ty, Type::Body | Type::Text) && binds_in_text(e) => {
                self.text_pattern(e, scope, bound);
            }
            _ => self.imitation_value(ty, e, scope, what),
        }
    }

    /// The dependency an operation or an observation names, its imitation's declaration, and the resource
    /// it names, all checked.
    fn dependency_of(
        &mut self,
        op: &Operation,
    ) -> Option<(
        DependencyDef,
        &'static pbt_imitation::Declaration,
        Option<String>,
    )> {
        let imitation = &op.imitation.name;
        if self.run_names.contains(imitation) {
            self.error(
                op.imitation.span.clone(),
                format!(
                    "`{imitation}` is run from its image, not imitated; send it a request with a protocol, as in `do http POST \"/\" to {imitation}` (ADR 0045)"
                ),
            );
            return None;
        }
        let decl = crate::imitation::imitation(imitation)?.declaration();
        // The dependency is the one the place names; without a place, the one the imitation imitates.
        let named = match &op.place {
            Some(p) => p.dependency.clone(),
            None => {
                let mut of = self
                    .dependencies
                    .iter()
                    .filter(|d| d.imitation == *imitation);
                match (of.next(), of.next()) {
                    (Some(d), None) => Ident {
                        name: d.name.clone(),
                        span: op.imitation.span.clone(),
                    },
                    _ => {
                        self.error(
                            op.name.span.clone(),
                            format!(
                                "`{imitation} {}` names its dependency after `to` or `from`, such as `to <dependency>.<resource>`",
                                op.name.name
                            ),
                        );
                        return None;
                    }
                }
            }
        };
        // A dependency whose block failed to check has been reported there.
        let Some(dep) = self
            .dependencies
            .iter()
            .find(|d| d.name == named.name)
            .cloned()
        else {
            if !self.dependency_names.contains(&named.name) {
                self.error(
                    named.span.clone(),
                    format!("`{}` is not a dependency", named.name),
                );
            }
            return None;
        };
        if dep.imitation != *imitation {
            self.error(
                op.imitation.span.clone(),
                format!(
                    "`{}` is imitated by `{}`, so its lines start with `{}`",
                    dep.name, dep.imitation, dep.imitation
                ),
            );
            return None;
        }
        let resource = match op.place.as_ref().map(|p| &p.resource) {
            Some(r) if dep.resources.iter().any(|x| x.name == r.name) => Some(r.name.clone()),
            Some(r) => {
                self.error(
                    r.span.clone(),
                    format!(
                        "`{}` is not a resource of `{}`; its resources are {}",
                        r.name,
                        dep.name,
                        protocol::names(dep.resources.iter().map(|x| x.name.as_str()))
                    ),
                );
                return None;
            }
            None if decl.resources.is_empty() => None,
            None => {
                let example = dep.resources.first().map_or("…", |r| r.name.as_str());
                self.error(
                    op.name.span.clone(),
                    format!(
                        "`{imitation} {}` acts on one of the dependency's resources, such as `to {}.{example}`",
                        op.name.name, dep.name
                    ),
                );
                return None;
            }
        };
        Some((dep, decl, resource))
    }

    #[allow(clippy::type_complexity)]
    /// Checks a `do` line on a dependency (ADR 0038) against its imitation's declaration. Its values are
    /// built from the action's arguments. Returns the operation, and the names its `any` slots bind with
    /// their types.
    fn operation(
        &mut self,
        op: &Operation,
        params: &[Param],
        param_types: &BTreeMap<String, Ty>,
    ) -> Option<(OperationDef, Vec<(String, Ty, Span)>)> {
        use pbt_imitation::{Part, Type};
        let errors = self.errors.len();
        let (dep, decl, resource) = self.dependency_of(op)?;
        let Some(od) = decl.operation(&op.name.name) else {
            self.error(
                op.name.span.clone(),
                format!(
                    "`{}` is not an operation of `{}`; its operations are {}",
                    op.name.name,
                    dep.imitation,
                    protocol::names(decl.operations.iter().map(|o| o.name))
                ),
            );
            return None;
        };
        let form = |dep: &DependencyDef| {
            let mut s = format!("do {} {}", dep.imitation, od.name);
            for part in &od.head {
                s.push(' ');
                match part {
                    Part::Word(w) => s.push_str(w),
                    Part::Slot { name, .. } => s.push_str(&format!("<{name}>")),
                    Part::Binds { name, .. } => s.push_str(&format!("new <{name}>")),
                }
            }
            if !decl.resources.is_empty() {
                s.push_str(&format!(" {} {}.<resource>", od.place, dep.name));
            }
            if !od.fields.is_empty() {
                let fields: Vec<String> =
                    od.fields.iter().map(|f| format!("{} …", f.name)).collect();
                s.push_str(&format!(" [with {}]", fields.join(", ")));
            }
            s
        };
        let wrong_place = op.place.as_ref().filter(|p| p.word.name != od.place);
        // What a delivery delivers may be left unnamed, when the action reads it with patterns (ADR 0062).
        let unnamed = od.delivers && op.head.is_empty();
        if (op.head.len() != od.head.len() && !unnamed) || wrong_place.is_some() {
            let span = wrong_place.map_or(op.name.span.clone(), |p| p.word.span.clone());
            self.error(
                span,
                format!(
                    "`{} {}` is written `{}`",
                    dep.imitation,
                    od.name,
                    form(&dep)
                ),
            );
            return None;
        }
        let scope = Scope {
            params: param_types,
            bindings: None,
            states: false,
            context: "an operation, which is built from the action's arguments",
        };
        let mut args = Vec::new();
        let mut binds = Vec::new();
        let mut delivers = od.delivers.then(Delivers::default);
        let mut read_binds: Vec<(String, Ty, Span)> = Vec::new();
        for (part, e) in od.head.iter().zip(&op.head) {
            match part {
                Part::Word(w) => {
                    if !matches!(&e.kind, ExprKind::Name(n) if n == w) {
                        self.error(
                            e.span.clone(),
                            format!(
                                "`{} {}` is written `{}`",
                                dep.imitation,
                                od.name,
                                form(&dep)
                            ),
                        );
                    }
                }
                Part::Binds { name, ty } => match &e.kind {
                    ExprKind::New(id) => {
                        if param_types.contains_key(&id.name)
                            || self.states.contains_key(&id.name)
                            || self.randoms.contains_key(&id.name)
                        {
                            self.error(
                                id.span.clone(),
                                format!("`{}` is already defined; choose another name", id.name),
                            );
                        }
                        let ty = self.imitation_type(*ty);
                        binds.push((id.name.clone(), ty, id.span.clone()));
                    }
                    _ => {
                        self.error(
                            e.span.clone(),
                            format!(
                                "the {name} is created by the step, so it is named with `new`, such as `new m` (ADR 0040)",
                            ),
                        );
                    }
                },
                Part::Slot { name, ty } if od.delivers && *ty == Type::Handle => {
                    // `any <name>` names what is delivered, for an action that reads it with patterns
                    // (ADR 0062).
                    if let ExprKind::Any(id, cond) = &e.kind {
                        if let Some(cond) = cond {
                            self.error(
                                cond.span.clone(),
                                format!("the {name} is taken by the patterns after `with`; a condition belongs beside an `any` among them"),
                            );
                        }
                        read_binds.push((id.name.clone(), Ty::Handle, id.span.clone()));
                        if let Some(d) = delivers.as_mut() {
                            d.handle = Some(id.name.clone());
                        }
                        continue;
                    }
                    // What is delivered is the imitation's pick, which the action whose argument can be drawn
                    // as it handles (ADR 0038).
                    let drawn = match &e.kind {
                        ExprKind::Name(n) => {
                            params.iter().find(|p| p.name.name == *n).and_then(|p| {
                                match p.from.as_slice() {
                                    [
                                        Source {
                                            kind: SourceKind::OneOf(state),
                                            ..
                                        },
                                    ] => Some((n.clone(), state.name.clone())),
                                    _ => None,
                                }
                            })
                        }
                        _ => None,
                    };
                    match drawn {
                        Some(drawn) => {
                            if let Some(d) = delivers.as_mut() {
                                d.drawn = Some(drawn);
                            }
                        }
                        None => self.error(
                            e.span.clone(),
                            format!(
                                "the {name} `{}` delivers is its pick; write an argument drawn with `one of <state>`, such as `m` in `action handle(m from one of sent)`, `any {}` with patterns after `with` on what put it, or leave it out (ADR 0062)",
                                dep.name,
                                &name[..1]
                            ),
                        ),
                    }
                }
                Part::Slot { name, ty } => {
                    self.imitation_value(*ty, e, &scope, &format!("`{name}`"));
                    args.push((name.to_string(), e.clone()));
                }
            }
        }
        if od.delivers {
            self.delivery_reads(op, &dep, &scope, &mut read_binds, delivers.as_mut());
        }
        for (field, value) in op.with.iter().filter(|_| !od.delivers) {
            let Some(f) = od.fields.iter().find(|f| f.name == field.name) else {
                self.infer(value, &scope);
                self.error(
                    field.span.clone(),
                    format!(
                        "`{}` is not a field of `{} {}`; its fields are {}",
                        field.name,
                        dep.imitation,
                        od.name,
                        protocol::names(od.fields.iter().map(|f| f.name))
                    ),
                );
                continue;
            };
            if args.iter().any(|(n, _)| *n == field.name) {
                self.error(
                    field.span.clone(),
                    format!("`{}` is given twice", field.name),
                );
                continue;
            }
            self.imitation_value(f.ty, value, &scope, &format!("`{}`", field.name));
            args.push((field.name.clone(), value.clone()));
        }
        for f in od.fields.iter().filter(|f| f.required) {
            if !op.with.iter().any(|(n, _)| n.name == f.name) {
                self.error(
                    op.name.span.clone(),
                    format!("`{} {}` needs `with {} …`", dep.imitation, od.name, f.name),
                );
            }
        }
        let drawn = delivers.as_ref().is_some_and(|d| d.drawn.is_some());
        // A slot that is neither has been reported; what the action has besides would only repeat it.
        let named = !op.head.is_empty();
        let slot_bad = named && !drawn && delivers.as_ref().is_some_and(|d| d.handle.is_none());
        if od.delivers && drawn && params.len() != 1 {
            self.error(
                op.name.span.clone(),
                format!(
                    "an action that `{}` delivers to has one argument: what is delivered",
                    dep.name
                ),
            );
        }
        if od.delivers && !drawn && !slot_bad && !params.is_empty() {
            self.error(
                params[0].name.span.clone(),
                format!(
                    "an action that reads what `{}` delivers with patterns has no arguments: what it reads is bound by the patterns' `any`s (ADR 0062)",
                    dep.name
                ),
            );
        }
        if od.delivers && !drawn && !slot_bad && op.with.is_empty() {
            self.error(
                op.name.span.clone(),
                format!(
                    "this action would take everything `{}` delivers on `{}`; say what it takes with patterns after `with`, on the fields of what put it, or draw it with `one of <state>` (ADR 0062)",
                    dep.name,
                    resource.as_deref().unwrap_or_default()
                ),
            );
        }
        if self.errors.len() > errors {
            return None;
        }
        Some((
            OperationDef {
                dependency: dep.name.clone(),
                imitation: dep.imitation.clone(),
                operation: od.name.to_string(),
                resource: resource.unwrap_or_default(),
                args,
                binds: binds.iter().map(|(n, _, _)| n.clone()).collect(),
                delivers,
            },
            binds.into_iter().chain(read_binds).collect(),
        ))
    }

    /// Checks a delivery line's fields (ADR 0062): patterns on the fields of the operation that put what is
    /// delivered, of one imitation's operation, such as an event's `source` and `detail`, binding with `any`.
    fn delivery_reads(
        &mut self,
        op: &Operation,
        dep: &DependencyDef,
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
        delivers: Option<&mut Delivers>,
    ) {
        if op.with.is_empty() {
            return;
        }
        let puts = crate::imitation::put_fields(&dep.imitation);
        let named: Vec<&str> = op.with.iter().map(|(f, _)| f.name.as_str()).collect();
        let Some((_, fields)) = puts
            .iter()
            .find(|(_, fields)| named.iter().all(|n| fields.iter().any(|f| f.name == *n)))
        else {
            let forms: Vec<String> = puts
                .iter()
                .map(|(imitation, fields)| {
                    format!(
                        "{} for what `{imitation}` put",
                        protocol::names(fields.iter().map(|f| f.name))
                    )
                })
                .collect();
            self.error(
                op.with[0].0.span.clone(),
                format!(
                    "a delivery line reads the fields of the operation that put what it delivers, all of one: {}",
                    forms.join("; ")
                ),
            );
            for (_, value) in &op.with {
                self.infer(value, scope);
            }
            return;
        };
        let mut reads = Vec::new();
        let start = bound.len();
        for (field, value) in &op.with {
            if reads.iter().any(|(n, _): &(String, Expr)| *n == field.name) {
                self.error(
                    field.span.clone(),
                    format!("`{}` is given twice", field.name),
                );
                continue;
            }
            let ty = fields
                .iter()
                .find(|f| f.name == field.name)
                .expect("found above")
                .ty;
            self.imitation_pattern(ty, value, scope, bound, &format!("`{}`", field.name));
            reads.push((field.name.clone(), value.clone()));
        }
        let names: Vec<String> = bound[start..].iter().map(|(n, _, _)| n.clone()).collect();
        let mut conditions = Vec::new();
        for (_, value) in &reads {
            any_conditions(value, &mut conditions);
        }
        let mut params = scope.params.clone();
        for (n, ty, _) in &bound[..] {
            params.insert(n.clone(), ty.clone());
        }
        let cond_scope = Scope {
            params: &params,
            bindings: None,
            states: true,
            context: "",
        };
        for c in &conditions {
            self.condition(c, &cond_scope, "`where`");
        }
        let where_ = conditions.into_iter().reduce(|a, b| {
            let span = a.span.start..b.span.end;
            Expr {
                kind: ExprKind::Binary(BinOp::And, Box::new(a), Box::new(b)),
                span,
            }
        });
        if let Some(d) = delivers {
            d.reads = reads;
            d.binds = names;
            d.where_ = where_;
        }
    }

    /// Checks an effect line about an imitated dependency (ADR 0038): one of its observations, with values
    /// to match for the head's slots and the fields given.
    fn dependency_effect(
        &mut self,
        op: &Operation,
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
    ) -> Option<EffectDefKind> {
        use pbt_imitation::Part;
        let Some((dep, decl, resource)) = self.dependency_of(op) else {
            // What the line names with `new` is still defined, so that a mistake in the dependency is
            // reported once, and not again wherever the name is used.
            for e in &op.head {
                if let ExprKind::New(id) = &e.kind {
                    bound.push((id.name.clone(), Ty::Handle, id.span.clone()));
                }
            }
            return None;
        };
        let Some(od) = decl.observation(&op.name.name) else {
            self.error(
                op.name.span.clone(),
                format!(
                    "`{}` is not something `{}` observes the service doing; it observes {}",
                    op.name.name,
                    dep.imitation,
                    protocol::names(decl.observations.iter().map(|o| o.name))
                ),
            );
            return None;
        };
        let mut fields = Vec::new();
        let mut binds = Vec::new();
        let mut news = Vec::new();
        // A part that binds may be left out, when the line does not name what the call created (ADR 0047).
        let named_parts = od
            .head
            .iter()
            .filter(|p| !matches!(p, Part::Binds { .. }))
            .count();
        let head: Vec<&Part> = if op.head.len() == od.head.len() {
            od.head.iter().collect()
        } else {
            od.head
                .iter()
                .filter(|p| !matches!(p, Part::Binds { .. }))
                .collect()
        };
        if op.head.len() != od.head.len() && op.head.len() != named_parts {
            self.error(
                op.name.span.clone(),
                format!(
                    "`expect {} {}` has {} values before `{}`",
                    dep.imitation,
                    od.name,
                    od.head.len(),
                    od.place
                ),
            );
            return None;
        }
        if let Some(p) = op.place.as_ref().filter(|p| p.word.name != od.place) {
            self.error(
                p.word.span.clone(),
                format!(
                    "`expect {} {}` names its resource after `{}`, as in `{} {}.{}`",
                    dep.imitation, od.name, od.place, od.place, dep.name, p.resource.name
                ),
            );
            return None;
        }
        for (part, e) in head.into_iter().zip(&op.head) {
            match part {
                Part::Word(w) => {
                    if !matches!(&e.kind, ExprKind::Name(n) if n == w) {
                        self.error(e.span.clone(), format!("expected `{w}`"));
                    }
                }
                Part::Binds { name, .. } => match &e.kind {
                    ExprKind::New(id) => {
                        binds.push((name.to_string(), id.name.clone()));
                        news.push((id.name.clone(), Ty::Handle, id.span.clone()));
                    }
                    _ => self.error(
                        e.span.clone(),
                        format!(
                            "the {name} is created by the call, so it is named with `new`, such as `new e` (ADR 0047)"
                        ),
                    ),
                },
                Part::Slot { name, ty } => {
                    self.imitation_value(*ty, e, scope, &format!("`{name}`"));
                    fields.push((name.to_string(), e.clone()));
                }
            }
        }
        for (field, value) in &op.with {
            if !od.fields.iter().any(|f| f.name == field.name) {
                self.infer(value, scope);
                self.error(
                    field.span.clone(),
                    format!(
                        "`{}` is not a field of `{} {}`; its fields are {}",
                        field.name,
                        dep.imitation,
                        od.name,
                        protocol::names(od.fields.iter().map(|f| f.name))
                    ),
                );
                continue;
            }
            let ty = od
                .fields
                .iter()
                .find(|f| f.name == field.name)
                .expect("checked above")
                .ty;
            self.imitation_pattern(ty, value, scope, bound, &format!("`{}`", field.name));
            fields.push((field.name.clone(), value.clone()));
        }
        bound.extend(news);
        Some(EffectDefKind::Dependency {
            dependency: dep.name.clone(),
            observation: od.name.to_string(),
            resource,
            fields,
            binds,
        })
    }

    /// Checks a `protocol` block (ADR 0032): known settings, each a literal, files read relative to the
    /// specification, and whatever the adapter checks of them.
    fn protocol_block(&mut self, name: &Ident, lines: &[SettingLine]) {
        let Some(adapter) = protocol::adapter(&name.name) else {
            self.error(
                name.span.clone(),
                format!(
                    "unknown protocol `{}`; the protocols are {}",
                    name.name,
                    protocol::names(protocol::adapters().map(|a| a.declaration().name.clone()))
                ),
            );
            return;
        };
        if self.settings.contains_key(&name.name) {
            self.error(
                name.span.clone(),
                format!("`{}` already has a `protocol` block", name.name),
            );
            return;
        }
        let decl = adapter.declaration();
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        for line in lines {
            let key = line.name.name.clone();
            let Some(setting) = decl.settings.iter().find(|s| s.name == key) else {
                self.error(
                    line.name.span.clone(),
                    format!(
                        "`{key}` is not a setting of `{}`; its settings are {}",
                        decl.name,
                        protocol::names(decl.settings.iter().map(|s| s.name.as_str()))
                    ),
                );
                continue;
            };
            if values.contains_key(&key) {
                self.error(line.name.span.clone(), format!("`{key}` is set twice"));
                continue;
            }
            let what = format!("`{key}`");
            let Some(text) = self.literal(&line.value, &what, "\"schema.graphql\"") else {
                continue;
            };
            let value = if setting.file {
                let path = self.base.join(&text);
                match std::fs::read_to_string(&path) {
                    Ok(contents) => contents,
                    Err(e) => {
                        self.error(
                            line.value.span.clone(),
                            format!("cannot read {}: {e}", path.display()),
                        );
                        continue;
                    }
                }
            } else {
                text
            };
            values.insert(key.clone(), value);
            self.setting_spans
                .insert((decl.name.clone(), key), line.value.span.clone());
        }
        let settings = with_defaults(decl, values);
        for problem in adapter.check_settings(&settings) {
            let span = match &problem.place {
                Place::Setting(s) => self
                    .setting_spans
                    .get(&(decl.name.clone(), s.clone()))
                    .cloned(),
                _ => None,
            }
            .unwrap_or(name.span.clone());
            self.error(span, problem.message);
        }
        self.settings.insert(name.name.clone(), settings);
    }

    /// A protocol's settings: those its block gives, or the defaults.
    fn settings_of(&self, protocol: &str) -> Settings {
        self.settings.get(protocol).cloned().unwrap_or_else(|| {
            let decl = protocol::adapter(protocol)
                .expect("a known protocol")
                .declaration();
            with_defaults(decl, BTreeMap::new())
        })
    }

    /// Checks a request against its protocol's declaration (ADR 0032), and asks the adapter to check its
    /// constants. Returns it with the shapes the adapter found for response fields.
    fn request(
        &mut self,
        r: &Request,
        scope: &Scope,
        action: &str,
    ) -> Option<(RequestDef, Vec<(String, Shape)>)> {
        let target = &r.service.name;
        match (&r.port, self.ports_of(target)) {
            // An entry point of an imitated dependency, such as an API of a gateway (ADR 0048).
            (Some(port), _) if self.is_entry_point(target, &port.name) => {}
            // A dependency run from an image has one address, and its name is the entry point (ADR 0045).
            (None, _) if self.run_names.contains(target) => {}
            (None, _) => self.error(
                r.service.span.clone(),
                format!(
                    "`{target}` is imitated; what pbt does with it is one of its imitation's operations, as in `do <imitation> <operation> … to {target}.<resource>`"
                ),
            ),
            (Some(port), _) if self.run_names.contains(target) => self.error(
                port.span.clone(),
                format!(
                    "`{target}` is run from its image and reached at its one address: `to {target}`, without a port"
                ),
            ),
            (Some(_), None) => {
                let message = if self.services.len() == 1 {
                    let (service, port) = self.example_port();
                    format!(
                        "`{}` is not the service; a request goes to a port of `{service}`, such as `to {service}.{port}`",
                        r.service.name
                    )
                } else {
                    let known = protocol::names(self.services.iter().map(|(n, _)| n.as_str()));
                    format!(
                        "`{}` is not a service; a request goes to a port of one of {known}",
                        r.service.name
                    )
                };
                self.error(r.service.span.clone(), message);
            }
            (Some(port), Some(ports)) if !ports.contains(&port.name) => {
                let known = ports
                    .iter()
                    .map(|p| format!("`{p}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let whose = if self.services.len() == 1 {
                    "the service".to_string()
                } else {
                    format!("`{}`", r.service.name)
                };
                let (one, many) = self.entry_word(&r.service.name);
                let hint = if known.is_empty() {
                    format!("{whose} declares no {many}")
                } else if self.services.len() == 1 {
                    format!("the service's {many} are {known}")
                } else {
                    format!("its {many} are {known}")
                };
                self.error(
                    port.span.clone(),
                    format!("`{}` is not a {one} of {whose}; {hint}", port.name),
                );
            }
            (Some(_), Some(_)) => {}
        }
        let adapter = protocol::adapter(&r.protocol.name).expect("parsed: a known protocol");
        let decl = adapter.declaration();
        let errors = self.errors.len();

        let mut head = Vec::new();
        let mut constants: Vec<(String, String, &Expr)> = Vec::new();
        let parts = decl.head.iter().filter(|p| !matches!(p, HeadPart::Word(_)));
        for (part, arg) in parts.zip(&r.head) {
            match (part, arg) {
                (HeadPart::Choice { name, .. }, HeadArg::Word(w)) => {
                    head.push((name.clone(), HeadValue::Word(w.name.clone())));
                }
                (HeadPart::Slot { name, ty, constant }, HeadArg::Expr(e)) => {
                    if *constant {
                        let literal = match &e.kind {
                            ExprKind::Raw { text, .. } => Some(text.clone()),
                            ExprKind::Str(parts)
                                if parts.iter().all(|p| matches!(p, StrPart::Lit(_))) =>
                            {
                                Some(
                                    parts
                                        .iter()
                                        .map(|p| match p {
                                            StrPart::Lit(s) => s.as_str(),
                                            StrPart::Interp(_) => unreachable!(),
                                        })
                                        .collect(),
                                )
                            }
                            _ => None,
                        };
                        match literal {
                            Some(text) => constants.push((name.clone(), text, e)),
                            None => self.error(
                                e.span.clone(),
                                format!(
                                    "the {name} is written out, without `{{…}}`, such as \"\"\"…\"\"\", so that it can be checked before anything runs"
                                ),
                            ),
                        }
                    } else if *ty == FieldType::Path {
                        if !matches!(e.kind, ExprKind::Str(_)) {
                            self.error(
                                e.span.clone(),
                                "the path must be a string, such as \"/kv/{key}\"",
                            );
                        }
                        self.infer(e, scope);
                    } else {
                        self.typed(e, *ty, scope, action, name);
                    }
                    head.push((name.clone(), HeadValue::Value(e.clone(), *ty)));
                }
                _ => unreachable!("parsed from the declaration"),
            }
        }

        let mut fields = Vec::new();
        let mut json = Vec::new();
        for (name, value) in &r.with {
            if fields
                .iter()
                .any(|(f, _, _): &(String, FieldType, Expr)| *f == name.name)
            {
                self.error(name.span.clone(), format!("`{}` is given twice", name.name));
                continue;
            }
            let Some((_, ty)) = decl.request_fields.iter().find(|(f, _)| *f == name.name) else {
                self.infer(value, scope);
                self.error(
                    name.span.clone(),
                    format!(
                        "`{}` is not a field of the `{}` request; its fields are {}",
                        name.name,
                        decl.name,
                        decl.request_names()
                    ),
                );
                continue;
            };
            if *ty == FieldType::Json || (*ty == FieldType::Body && is_json(value)) {
                json.push(name.name.clone());
            }
            self.typed(value, *ty, scope, action, &name.name);
            fields.push((name.name.clone(), *ty, value.clone()));
        }
        if self.errors.len() > errors {
            return None;
        }

        let settings = self.settings_of(&decl.name);
        fn keys(e: &Expr) -> Option<Vec<&str>> {
            match &e.kind {
                ExprKind::Object {
                    spread: None,
                    fields,
                    ..
                } => Some(fields.iter().map(|f| f.key.as_str()).collect()),
                _ => None,
            }
        }
        let checked = adapter.check(
            &protocol::CheckRequest {
                constants: constants
                    .iter()
                    .map(|(n, t, _)| (n.as_str(), t.as_str()))
                    .collect(),
                fields: r
                    .with
                    .iter()
                    .map(|(n, v)| (n.name.as_str(), keys(v)))
                    .collect(),
            },
            &settings,
        );
        for problem in &checked.problems {
            let span = match &problem.place {
                Place::Constant { slot, at } => constants
                    .iter()
                    .find(|(n, _, _)| n == slot)
                    .map(|(_, _, e)| constant_span(e, at.clone())),
                Place::Field { name, key } => {
                    r.with.iter().find(|(n, _)| n.name == *name).map(|(n, v)| {
                        match (&v.kind, key) {
                            (ExprKind::Object { fields, .. }, Some(key)) => fields
                                .iter()
                                .find(|f| f.key == *key)
                                .map_or(v.span.clone(), |f| f.key_span.clone()),
                            _ => n.span.start..v.span.end,
                        }
                    })
                }
                Place::Setting(s) => self
                    .setting_spans
                    .get(&(decl.name.clone(), s.clone()))
                    .cloned(),
                Place::Request => None,
            }
            .unwrap_or(r.protocol.span.start..r.port.as_ref().unwrap_or(&r.service).span.end);
            self.error(span, problem.message.clone());
        }
        if !checked.problems.is_empty() {
            return None;
        }
        Some((
            RequestDef {
                protocol: decl.name.clone(),
                head,
                fields,
                json,
                port: match &r.port {
                    Some(port) => format!("{}.{}", r.service.name, port.name),
                    None => r.service.name.clone(),
                },
                opens: checked.opens,
            },
            checked.shapes,
        ))
    }

    /// Checks a value sent in a request, of a field or a slot of type `ty`.
    fn typed(&mut self, e: &Expr, ty: FieldType, scope: &Scope, action: &str, field: &str) {
        match ty {
            FieldType::Handle => unreachable!("no protocol sends a handle"),
            FieldType::Body if is_json(e) => self.json(e, scope, None),
            FieldType::Body => {
                let t = self.infer(e, scope);
                self.body_types
                    .push((action.to_string(), field.to_string(), t.clone()));
                self.wire(t, e);
            }
            FieldType::Json => {
                if is_json(e) {
                    self.json(e, scope, None);
                } else {
                    let t = self.infer(e, scope);
                    self.wire(t, e);
                }
            }
            FieldType::Headers => {
                let ExprKind::Object {
                    spread: None,
                    fields,
                    rest: false,
                } = &e.kind
                else {
                    self.infer(e, scope);
                    self.error(
                        e.span.clone(),
                        "headers are written out as an object of names and text, such as {\"Authorization\": \"Bearer {token}\"}",
                    );
                    return;
                };
                for f in fields {
                    let t = self.infer(&f.value, scope);
                    if !self.unify(&t, &Ty::Text) {
                        let found = self.describe(&t);
                        self.error(
                            f.value.span.clone(),
                            format!("a header's value is text, but this is {found}"),
                        );
                    }
                }
            }
            FieldType::Integer | FieldType::Text | FieldType::Path => {
                let want = if ty == FieldType::Integer {
                    Ty::Num
                } else {
                    Ty::Text
                };
                let t = self.infer(e, scope);
                if !self.unify(&t, &want) {
                    let (want, found) = (self.describe(&want), self.describe(&t));
                    self.error(
                        e.span.clone(),
                        format!("`{field}` is {want}, but this is {found}"),
                    );
                }
            }
        }
    }

    /// Checks a response field's pattern against the shape its request gives it (ADR 0032): fields the
    /// selection has, `null` only where it may be, lists where there are lists.
    fn shape(&mut self, e: &Expr, shape: &Shape, path: &str) {
        let (nullable, kind) = match shape {
            Shape::Leaf { nullable } => (*nullable, "a value without fields"),
            Shape::Object { nullable, .. } => (*nullable, "an object"),
            Shape::List { nullable, .. } => (*nullable, "a list"),
        };
        match (&e.kind, shape) {
            (ExprKind::Null, _) if !nullable => self.error(
                e.span.clone(),
                format!("`{path}` is never `null`: the schema makes it non-null"),
            ),
            (
                ExprKind::Object {
                    spread,
                    fields,
                    rest,
                },
                Shape::Object {
                    fields: selected,
                    exact,
                    ..
                },
            ) => {
                for f in fields {
                    match selected.iter().find(|(k, _)| *k == f.key) {
                        Some((_, inner)) => {
                            self.shape(&f.value, inner, &format!("{path}.{}", f.key))
                        }
                        None => self.error(
                            f.key_span.clone(),
                            format!(
                                "the document selects no `{}` in `{path}`; it selects {}",
                                f.key,
                                protocol::names(selected.iter().map(|(k, _)| k.as_str()))
                            ),
                        ),
                    }
                }
                let missing: Vec<&str> = selected
                    .iter()
                    .filter(|(k, _)| !fields.iter().any(|f| f.key == *k))
                    .map(|(k, _)| k.as_str())
                    .collect();
                if *exact && !rest && spread.is_none() && !missing.is_empty() {
                    self.error(
                        e.span.clone(),
                        format!(
                            "the document also selects {} in `{path}`, so this object never matches; add {}, or end it with `...`",
                            protocol::names(&missing),
                            if missing.len() == 1 { "it" } else { "them" }
                        ),
                    );
                }
            }
            (ExprKind::List { items, .. }, Shape::List { element, .. }) => {
                for (i, item) in items.iter().enumerate() {
                    self.shape(item, element, &format!("{path}[{i}]"));
                }
            }
            (ExprKind::Object { .. }, _) | (ExprKind::List { .. }, _) => {
                let written = if matches!(e.kind, ExprKind::List { .. }) {
                    "a list"
                } else {
                    "an object"
                };
                self.error(
                    e.span.clone(),
                    format!(
                        "`{path}` is {kind} in the document's selection, but this is {written}"
                    ),
                );
            }
            _ => {}
        }
    }

    fn expect(
        &mut self,
        decl: &Declaration,
        expect: &Expect,
        scope: &Scope,
        params: &BTreeMap<String, Ty>,
        bound: &mut Vec<(String, Ty, Span)>,
    ) -> Vec<(String, Expr)> {
        let mut out: Vec<(String, Expr)> = Vec::new();
        for (field, value) in &expect.fields {
            if out.iter().any(|(f, _)| *f == field.name) {
                self.error(
                    field.span.clone(),
                    format!("`{}` is expected twice", field.name),
                );
                continue;
            }
            let Some(field_ty) = decl.response_field(&field.name).map(|f| f.ty) else {
                self.infer(value, scope);
                self.error(
                    field.span.clone(),
                    format!(
                        "`{}` is not a field of the `{}` response; its fields are {}",
                        field.name,
                        decl.name,
                        decl.response_names()
                    ),
                );
                continue;
            };
            out.push((field.name.clone(), value.clone()));
            // `new <name>` names a handle the response opens (ADR 0040).
            if field_ty == FieldType::Handle
                && let ExprKind::New(id) = &value.kind
            {
                if bound.iter().any(|(n, _, _)| *n == id.name) {
                    self.error(
                        id.span.clone(),
                        format!("`{}` is bound twice in this rule", id.name),
                    );
                } else {
                    bound.push((id.name.clone(), Ty::Handle, id.span.clone()));
                    self.no_shadowing(&bound[bound.len() - 1..], params);
                }
                continue;
            }
            // `any <name>` as a field's whole value binds it, with the field's type (ADR 0028).
            if let ExprKind::Any(id, _) = &value.kind
                && field_ty != FieldType::Handle
            {
                if bound.iter().any(|(n, _, _)| *n == id.name) {
                    self.error(
                        id.span.clone(),
                        format!("`{}` is bound twice in this rule", id.name),
                    );
                } else {
                    let ty = match field_ty {
                        FieldType::Integer => Ty::Num,
                        FieldType::Json => self.fresh(),
                        FieldType::Headers => {
                            self.error(
                                id.span.clone(),
                                "`headers` is matched by the headers it lists, such as headers {\"Content-Type\": any type}",
                            );
                            continue;
                        }
                        _ => Ty::Text,
                    };
                    bound.push((id.name.clone(), ty, id.span.clone()));
                    self.no_shadowing(&bound[bound.len() - 1..], params);
                }
                continue;
            }
            match field_ty {
                FieldType::Handle => {
                    if !matches!(value.kind, ExprKind::Any(..)) {
                        self.infer(value, scope);
                    }
                    self.error(
                        value.span.clone(),
                        format!(
                            "a {0} is opened by the response, so it is named with `new`, such as `expect response with {0} new s` (ADR 0040)",
                            field.name
                        ),
                    );
                    out.pop();
                }
                FieldType::Body | FieldType::Json if is_json(value) => {
                    let before = bound.len();
                    self.json(value, scope, Some(bound));
                    self.no_shadowing(&bound[before..], params);
                }
                FieldType::Body | FieldType::Text if binds_in_text(value) => {
                    let before = bound.len();
                    self.text_pattern(value, scope, bound);
                    self.no_shadowing(&bound[before..], params);
                }
                FieldType::Body => {
                    // Text, or an object or a list compared as JSON (ADR 0028); decided once types are known.
                    let ty = self.infer(value, scope);
                    self.deferred.push(Deferred::Body {
                        ty,
                        span: value.span.clone(),
                    });
                }
                FieldType::Json => {
                    let ty = self.infer(value, scope);
                    self.wire(ty, value);
                }
                FieldType::Headers => {
                    let before = bound.len();
                    self.headers_pattern(value, scope, bound);
                    self.no_shadowing(&bound[before..], params);
                }
                FieldType::Integer | FieldType::Text | FieldType::Path => {
                    let want = if field_ty == FieldType::Integer {
                        Ty::Num
                    } else {
                        Ty::Text
                    };
                    let ty = self.infer(value, scope);
                    if !self.unify(&ty, &want) {
                        let (want, found) = (self.describe(&want), self.describe(&ty));
                        self.error(
                            value.span.clone(),
                            format!("`{}` is {want}, but this is {found}", field.name),
                        );
                        out.pop();
                    }
                }
            }
        }
        out
    }

    /// Checks a `headers` pattern: an object of header names, each text, possibly with `{any name}`, or
    /// `any name`. Headers not listed are allowed.
    fn headers_pattern(&mut self, e: &Expr, scope: &Scope, bound: &mut Vec<(String, Ty, Span)>) {
        let ExprKind::Object {
            spread: None,
            fields,
            ..
        } = &e.kind
        else {
            self.infer(e, scope);
            self.error(
                e.span.clone(),
                "`headers` is an object of the headers that must be present, such as {\"Content-Type\": \"application/json\"}",
            );
            return;
        };
        for f in fields {
            match &f.value.kind {
                ExprKind::Any(id, _) => self.bind_text(id, bound),
                _ if binds_in_text(&f.value) => self.text_pattern(&f.value, scope, bound),
                _ => {
                    let t = self.infer(&f.value, scope);
                    if !self.unify(&t, &Ty::Text) {
                        let found = self.describe(&t);
                        self.error(
                            f.value.span.clone(),
                            format!("a header's value is text, but this is {found}"),
                        );
                    }
                }
            }
        }
    }

    /// Checks an effect line (ADR 0021), collecting the names its patterns bind in `bound`. Its `where` is
    /// checked by the caller, which knows what else is bound.
    fn effect(
        &mut self,
        e: &Effect,
        scope: &Scope,
        params: &BTreeMap<String, Ty>,
        bound: &mut Vec<(String, Ty, Span)>,
    ) -> Option<EffectDef> {
        if e.eventually.is_some() {
            return self.eventually(e, scope, params);
        }

        let start = bound.len();
        let errors = self.errors.len();
        // With `for each`, the line's values see each element by its name, and the line binds nothing.
        let mut each_params;
        let each_scope;
        let (scope, each) = match &e.each {
            None => (scope, None),
            Some(each) => {
                let collection = self.infer(&each.collection, scope);
                let element = match self.element(&collection) {
                    Some(t) => t,
                    None => {
                        let found = self.describe(&collection);
                        self.error(
                            each.collection.span.clone(),
                            format!("`for each` needs a map, a set or a list after `in`, but this is {found}"),
                        );
                        self.fresh()
                    }
                };
                let n = &each.name.name;
                if scope.params.contains_key(n)
                    || scope.bindings.is_some_and(|b| b.contains_key(n))
                    || self.states.contains_key(n)
                    || self.randoms.contains_key(n)
                {
                    self.error(
                        each.name.span.clone(),
                        format!("`{n}` is already defined; choose another name for each element"),
                    );
                }
                each_params = scope.params.clone();
                each_params.insert(n.clone(), element);
                each_scope = Scope {
                    params: &each_params,
                    bindings: scope.bindings,
                    states: scope.states,
                    context: scope.context,
                };
                if let Some(f) = &each.filter {
                    self.condition(f, &each_scope, "`if`");
                }
                if let Some(d) = &e.within {
                    self.duration(d, &each_scope);
                }
                if let Some(w) = &e.where_ {
                    self.error(
                        w.span.clone(),
                        "a line in a `for each` block binds nothing, so it has no `where` of its own; keep the elements that meet the condition with `for each … if`",
                    );
                }
                (
                    &each_scope,
                    Some(EachDef {
                        name: n.clone(),
                        collection: each.collection.clone(),
                        filter: each.filter.clone(),
                    }),
                )
            }
        };
        let kind = match &e.kind {
            EffectKind::Dependency(op) => self.dependency_effect(op, scope, bound)?,
            EffectKind::Event { handle, fields } | EffectKind::End { handle, fields } => {
                let end = matches!(e.kind, EffectKind::End { .. });
                self.event(handle, fields, end, scope, bound)?
            }
            EffectKind::File {
                change,
                path,
                contents,
            } => {
                let path = self.path_pattern(path, scope, bound);
                if let Some(c) = contents {
                    self.value_pattern(c, scope, bound, "contents");
                }
                EffectDefKind::File {
                    change: *change,
                    path: path?,
                    contents: contents.clone(),
                }
            }
            EffectKind::Http {
                method,
                path,
                destination,
                from,
                fields,
                answered,
            } => self.http_effect(
                e,
                method,
                path,
                destination.as_ref(),
                from.as_ref(),
                fields,
                answered,
                scope,
                bound,
            )?,
            EffectKind::Connection {
                destination,
                contents,
            } => {
                let destination = self.destination(destination, false);
                if let Some(c) = contents {
                    self.value_pattern(c, scope, bound, "contents");
                }
                EffectDefKind::Connection {
                    destination: destination?,
                    contents: contents.clone(),
                }
            }
        };
        // Events are read from connections the framework holds, so they need no observing (ADR 0034).
        // Nor are what the service does to an imitated dependency, which the imitation reports (ADR 0038,
        // 0031), and what a dependency imitated from its specification sends (ADR 0052).
        if matches!(
            kind,
            EffectDefKind::File { .. }
                | EffectDefKind::Connection { .. }
                | EffectDefKind::Http { from: None, .. }
        ) {
            self.uses_effects = true;
        }
        self.no_shadowing(&bound[start..], params);
        if each.is_some()
            && let Some((n, _, span)) = bound.get(start)
        {
            self.error(
                span.clone(),
                format!(
                    "a line in a `for each` block stands for several lines, so it cannot bind `{n}`; write the value each must have"
                ),
            );
        }
        if self.errors.len() > errors {
            return None;
        }
        Some(EffectDef {
            kind,
            within: e.within.clone(),
            where_: e.where_.clone(),
            each,
            eventually: false,
            block: None,
        })
    }

    /// Checks an `eventually` line (ADR 0052). It is owed after later steps, so it says nothing about speed,
    /// and what it binds can be used only in its block, which runs when it is met.
    fn eventually(
        &mut self,
        e: &Effect,
        scope: &Scope,
        params: &BTreeMap<String, Ty>,
    ) -> Option<EffectDef> {
        if let Some(d) = &e.within {
            self.error(
                d.span.clone(),
                "an `eventually` line is owed after later steps, so it has no `within`; `within` bounds what a step causes in the step itself (ADR 0052)",
            );
        }
        let line = Effect {
            eventually: None,
            block: None,
            ..e.clone()
        };
        let mut own = Vec::new();
        self.owing = true;
        let def = self.effect(&line, scope, params, &mut own);
        self.owing = false;
        let def = def?;
        let mut block = None;
        match (&e.block, &def.kind) {
            // What the service does each time a dependency sends it this, read as an action whose
            // stimulus is the request (ADR 0052).
            (
                Some(b),
                EffectDefKind::Http {
                    method,
                    destination,
                    from: Some(_),
                    ..
                },
            ) => {
                let mut names: BTreeMap<String, Ty> = scope.params.clone();
                names.extend(
                    scope
                        .bindings
                        .into_iter()
                        .flatten()
                        .map(|(n, t)| (n.clone(), t.clone())),
                );
                names.extend(own.iter().map(|(n, t, _)| (n.clone(), t.clone())));
                block = self.reaction(method, destination, b, names);
            }
            (Some(b), _) => {
                let span = b
                    .stmts
                    .first()
                    .map_or(e.eventually.clone().unwrap_or_default(), |s| s.span.clone());
                self.error(
                    span,
                    "a block after an `eventually` line says what the service does with a request a dependency sends it, `from <dependency>`; for the service's own effects it is not supported yet",
                );
            }
            (None, _) => {
                if let Some((n, _, span)) = own.first() {
                    self.error(
                        span.clone(),
                        format!(
                            "`{n}` is bound on an `eventually` line, which may be met after later steps, so it can be used only in the line's block, `-> {{ … }}`; write the value it must have (ADR 0052)"
                        ),
                    );
                }
            }
        }
        Some(EffectDef {
            eventually: true,
            block,
            ..def
        })
    }

    /// Checks the block after an `eventually` line for a request a dependency sends the service, as an
    /// action whose stimulus is that request, which sees `names` as arguments (ADR 0052). The index of the
    /// action among the reactions.
    fn reaction(
        &mut self,
        method: &str,
        destination: &str,
        b: &Block,
        names: BTreeMap<String, Ty>,
    ) -> Option<usize> {
        let (service, port) = destination.split_once('.')?;
        let span = b.stmts.first().map_or(0..0, |s| s.span.clone());
        let ident = |n: &str| Ident {
            name: n.to_string(),
            span: span.clone(),
        };
        let stimulus = Stmt {
            comments: Vec::new(),
            kind: StmtKind::Request(Request {
                protocol: ident("http"),
                head: vec![
                    HeadArg::Word(ident(method)),
                    HeadArg::Expr(Expr {
                        kind: ExprKind::Str(vec![StrPart::Lit("/".into())]),
                        span: span.clone(),
                    }),
                ],
                service: ident(service),
                port: Some(ident(port)),
                with: Vec::new(),
            }),
            span: span.clone(),
        };
        let body = Block {
            stmts: std::iter::once(stimulus)
                .chain(b.stmts.iter().cloned())
                .collect(),
            trailing: Vec::new(),
        };
        let outer = self.current_action.clone();
        let name = ident(&format!("{outer}#{}", self.reactions.len()));
        let used = std::mem::take(&mut self.used);
        let extra = self.extra_params.replace(names);
        let def = self.action(&name, &[], &body);
        self.extra_params = extra;
        self.used = used;
        self.current_action = outer.clone();
        let mut def = def?;
        def.request = None;
        def.reaction = Some(outer);
        self.reactions.push(def);
        Some(self.reactions.len() - 1)
    }

    /// Checks an event line or an end line (ADR 0034): its handle, and its fields against those the
    /// protocols that open sessions declare. Patterns whose shape an opening determines are checked once
    /// every opening is known.
    fn event(
        &mut self,
        handle: &Expr,
        fields: &[(Ident, Expr)],
        end: bool,
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
    ) -> Option<EffectDefKind> {
        let span = handle.span.clone();
        self.first_event_line.get_or_insert(span.clone());
        let ty = self.infer(handle, scope);
        if !self.unify(&ty, &Ty::Handle) {
            let found = self.describe(&ty);
            self.error(
                span.clone(),
                format!("an event is on a subscription, but this is {found}"),
            );
        }
        let Some(session) = self.session_protocols.first().map(|p| {
            protocol::adapter(p)
                .expect("a known protocol")
                .declaration()
                .session
                .clone()
                .expect("a protocol with sessions")
        }) else {
            self.error(
                span,
                "no request in this specification can open a subscription, so there are no events to expect",
            );
            return None;
        };
        let (declared, what) = if end {
            (&session.end_fields, "the end of a subscription")
        } else {
            (&session.event_fields, "an event")
        };
        let mut out: Vec<(String, Expr)> = Vec::new();
        for (field, value) in fields {
            if out.iter().any(|(f, _)| *f == field.name) {
                self.error(
                    field.span.clone(),
                    format!("`{}` is expected twice", field.name),
                );
                continue;
            }
            if !declared.iter().any(|f| f.name == field.name) {
                self.infer(value, scope);
                self.error(
                    field.span.clone(),
                    format!(
                        "`{}` is not a field of {what}; its fields are {}",
                        field.name,
                        protocol::names(declared.iter().map(|f| f.name.as_str()))
                    ),
                );
                continue;
            }
            if is_json(value) {
                self.json(value, scope, Some(bound));
            } else if let ExprKind::Any(id, _) = &value.kind {
                if bound.iter().any(|(n, _, _)| *n == id.name) {
                    self.error(
                        id.span.clone(),
                        format!("`{}` is bound twice in this rule", id.name),
                    );
                } else {
                    let t = self.fresh();
                    bound.push((id.name.clone(), t, id.span.clone()));
                }
            } else {
                let t = self.infer(value, scope);
                self.wire(t, value);
            }
            self.event_patterns
                .push((field.name.clone(), value.clone()));
            out.push((field.name.clone(), value.clone()));
        }
        for f in declared {
            if let Some(v) = &f.left_out
                && !out.iter().any(|(n, _)| *n == f.name)
            {
                out.push((f.name.clone(), json_expr(v)));
            }
        }
        Some(EffectDefKind::Event {
            handle: handle.clone(),
            end,
            fields: out,
        })
    }

    /// Checks event lines' patterns against the shapes the openings give their fields (ADR 0034): a pattern
    /// must fit one opening's. Without an opening, there are no events to expect.
    fn event_shapes(&mut self) {
        if self.session_shapes.is_empty() {
            if let Some(span) = self.first_event_line.take() {
                self.error(
                    span,
                    "no action opens a subscription, so there are no events to expect",
                );
            }
            return;
        }
        for (field, pattern) in std::mem::take(&mut self.event_patterns) {
            let candidates: Vec<Shape> = self
                .session_shapes
                .iter()
                .filter_map(|shapes| shapes.iter().find(|(f, _)| *f == field))
                .map(|(_, s)| s.clone())
                .collect();
            if candidates.len() < self.session_shapes.len() {
                // An opening whose shape is not known allows anything.
                continue;
            }
            let before = self.errors.len();
            let mut first = None;
            for shape in &candidates {
                let at = self.errors.len();
                self.shape(&pattern, shape, &field);
                if self.errors.len() == at {
                    first = None;
                    break;
                }
                let found: Vec<Diagnostic> = self.errors.drain(at..).collect();
                first.get_or_insert(found);
            }
            self.errors.truncate(before);
            if let Some(found) = first {
                self.errors.extend(found);
            }
        }
    }

    /// Reports names bound in a pattern that are already arguments, states or `random` definitions.
    fn no_shadowing(&mut self, bound: &[(String, Ty, Span)], params: &BTreeMap<String, Ty>) {
        for (n, _, span) in bound {
            if params.contains_key(n) || self.states.contains_key(n) || self.randoms.contains_key(n)
            {
                self.errors.push(Diagnostic::new(
                    span.clone(),
                    format!("`{n}` is already defined; choose another name for this value"),
                ));
            }
        }
    }

    /// Binds `id` as text in a pattern.
    fn bind_text(&mut self, id: &Ident, bound: &mut Vec<(String, Ty, Span)>) {
        if bound.iter().any(|(n, _, _)| *n == id.name) {
            self.error(
                id.span.clone(),
                format!("`{}` is bound twice in this rule", id.name),
            );
        } else {
            bound.push((id.name.clone(), Ty::Text, id.span.clone()));
        }
    }

    /// Checks a string pattern's parts: `{any name}` binds text, any other `{…}` inserts a value.
    fn text_pattern(&mut self, e: &Expr, scope: &Scope, bound: &mut Vec<(String, Ty, Span)>) {
        let ExprKind::Str(parts) = &e.kind else {
            unreachable!("a string pattern")
        };
        let mut after_any = false;
        for part in parts {
            match part {
                StrPart::Interp(x) => match &x.kind {
                    ExprKind::Any(id, _) => {
                        if after_any {
                            self.error(
                                x.span.clone(),
                                "two `{any …}` side by side cannot be told apart; put text between them",
                            );
                        }
                        self.bind_text(id, bound);
                        after_any = true;
                    }
                    _ => {
                        let ty = self.infer(x, scope);
                        if matches!(self.resolve(&ty), Ty::Map(..) | Ty::Set(_)) {
                            let found = self.describe(&ty);
                            self.error(
                                x.span.clone(),
                                format!("a value in text is text or an integer; this is {found}"),
                            );
                        } else {
                            self.wire(ty, x);
                        }
                        after_any = false;
                    }
                },
                StrPart::Lit(_) => after_any = false,
            }
        }
    }

    /// Checks a file's or a request's path (ADR 0021): an absolute path, with `{…}`, `{any name}` within a
    /// segment, and a final `/...` for anything below.
    fn path_pattern(
        &mut self,
        e: &Expr,
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
    ) -> Option<PathPattern> {
        let ExprKind::Str(parts) = &e.kind else {
            self.infer(e, scope);
            self.error(
                e.span.clone(),
                "a path is a string, such as \"/data/{any name}\"",
            );
            return None;
        };
        if !matches!(parts.first(), Some(StrPart::Lit(s)) if s.starts_with('/')) {
            self.error(e.span.clone(), "a path starts with `/`");
        }
        self.text_pattern(e, scope, bound);
        let mut parts = parts.clone();
        let mut rest = false;
        if let Some(StrPart::Lit(s)) = parts.last_mut()
            && s.ends_with("/...")
        {
            s.truncate(s.len() - "...".len());
            rest = true;
        }
        Some(PathPattern { parts, rest })
    }

    /// Checks a file's contents or a request's body: text, possibly with `{any name}`, or a JSON pattern.
    fn value_pattern(
        &mut self,
        e: &Expr,
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
        what: &str,
    ) {
        if is_json(e) {
            self.json(e, scope, Some(bound));
        } else if binds_in_text(e) {
            self.text_pattern(e, scope, bound);
        } else {
            let ty = self.infer(e, scope);
            if !self.unify(&ty, &Ty::Text) {
                let found = self.describe(&ty);
                self.error(
                    e.span.clone(),
                    format!("{what} is text or a JSON pattern; this is {found}"),
                );
            }
        }
    }

    /// A destination written literally: `"<host>:<port>"`.
    fn destination(&mut self, e: &Expr, http: bool) -> Option<String> {
        const HELP: &str = "a destination is a host name or an IPv4 address and a port, written out, such as \"hooks.test:80\"";
        let text = match &e.kind {
            ExprKind::Str(parts) if parts.iter().all(|p| matches!(p, StrPart::Lit(_))) => parts
                .iter()
                .map(|p| match p {
                    StrPart::Lit(s) => s.as_str(),
                    StrPart::Interp(_) => unreachable!(),
                })
                .collect::<String>(),
            _ => {
                self.error(e.span.clone(), HELP);
                return None;
            }
        };
        let parsed = text.rsplit_once(':').and_then(|(host, port)| {
            let ok = !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
            let port = port.parse::<u16>().ok()?;
            ok.then(|| (host.to_ascii_lowercase(), port))
        });
        let Some((host, port)) = parsed else {
            self.error(e.span.clone(), HELP);
            return None;
        };
        self.destinations.push((
            Destination {
                host: host.clone(),
                port,
                http,
            },
            e.span.clone(),
        ));
        Some(format!("{host}:{port}"))
    }

    /// Checks a JSON value: a request's body, or with `bound`, a response pattern whose `any` names are
    /// collected there.
    fn json(&mut self, e: &Expr, scope: &Scope, mut bound: Option<&mut Vec<(String, Ty, Span)>>) {
        match &e.kind {
            ExprKind::Object { fields, spread, .. } => {
                if let Some(x) = spread {
                    let ty = self.infer(x, scope);
                    let object = self.new_record(BTreeMap::new());
                    if !self.unify(&ty, &object) {
                        let found = self.describe(&ty);
                        self.error(
                            x.span.clone(),
                            format!("`...` copies the fields of an object, but this is {found}"),
                        );
                    }
                }
                for (i, f) in fields.iter().enumerate() {
                    if fields[..i].iter().any(|g| g.key == f.key) {
                        self.error(
                            f.key_span.clone(),
                            format!("the field \"{}\" appears twice", f.key),
                        );
                    }
                    self.json(&f.value, scope, bound.as_deref_mut());
                }
            }
            ExprKind::List { items, rest } => {
                if *rest && bound.is_none() {
                    self.error(
                        e.span.clone(),
                        "`...` in a list is for patterns; a value sent has all its elements written out",
                    );
                }
                for item in items {
                    self.json(item, scope, bound.as_deref_mut());
                }
            }
            ExprKind::Null => {}
            ExprKind::New(_) => self.error(e.span.clone(), NEW_ONLY_FOR_HANDLES),
            ExprKind::Any(id, _) => match bound {
                Some(bound) => {
                    if bound.iter().any(|(n, _, _)| *n == id.name) {
                        self.error(
                            id.span.clone(),
                            format!("`{}` is bound twice in this pattern", id.name),
                        );
                    } else {
                        let ty = self.fresh();
                        bound.push((id.name.clone(), ty, id.span.clone()));
                    }
                }
                None => {
                    self.error(e.span.clone(), ANY_ONLY_IN_PATTERNS);
                }
            },
            _ => {
                let ty = self.infer(e, scope);
                if matches!(self.resolve(&ty), Ty::Map(..) | Ty::Set(_)) {
                    let found = self.describe(&ty);
                    self.error(
                        e.span.clone(),
                        format!("a value in JSON is text, an integer, `true`, `false` or `null`; this is {found}"),
                    );
                } else {
                    self.wire(ty, e);
                }
            }
        }
    }

    /// Checks an `afterwards` line and translates it into the update it determines.
    fn afterwards(&mut self, post: &Post, scope: &Scope) -> Option<Update> {
        let not_single = |c: &mut Checker, span: Span| {
            c.error(
                span,
                "this does not determine a single next state; an `afterwards` line is `x becomes …`, `x[k] becomes …`, `k in s` or `k not in x`, where `x` and `s` are states",
            );
        };
        match post {
            Post::BecomesEach(target, value, each) => {
                let collection = self.infer(&each.collection, scope);
                let element = match self.element(&collection) {
                    Some(t) => t,
                    None => {
                        let found = self.describe(&collection);
                        self.error(
                            each.collection.span.clone(),
                            format!("`for each` needs a map, a set or a list after `in`, but this is {found}"),
                        );
                        return None;
                    }
                };
                let n = &each.name.name;
                if scope.params.contains_key(n)
                    || scope.bindings.is_some_and(|b| b.contains_key(n))
                    || self.states.contains_key(n)
                    || self.randoms.contains_key(n)
                {
                    self.error(
                        each.name.span.clone(),
                        format!("`{n}` is already defined; choose another name for each element"),
                    );
                    return None;
                }
                let mut params = scope.params.clone();
                params.insert(n.clone(), element);
                let inner = Scope {
                    params: &params,
                    bindings: scope.bindings,
                    states: scope.states,
                    context: scope.context,
                };
                if let Some(f) = &each.filter {
                    self.condition(f, &inner, "`if`");
                }
                let update =
                    self.afterwards(&Post::Becomes(target.clone(), value.clone()), &inner)?;
                Some(Update::Each(
                    EachDef {
                        name: n.clone(),
                        collection: each.collection.clone(),
                        filter: each.filter.clone(),
                    },
                    Box::new(update),
                ))
            }
            Post::Becomes(target, _) if matches!(&target.kind, ExprKind::Name(x) if x == NOW) => {
                self.error(
                    target.span.clone(),
                    "time is moved by an action of its own, `do clock advance <duration>`, not by an `afterwards` line (ADR 0039)",
                );
                None
            }
            Post::Becomes(target, value) => {
                let (state, span, update) = match &target.kind {
                    ExprKind::Name(x) => (
                        x.clone(),
                        target.span.clone(),
                        Update::Set(x.clone(), value.clone()),
                    ),
                    ExprKind::Index(m, k) => match &m.kind {
                        ExprKind::Name(x) => (
                            x.clone(),
                            m.span.clone(),
                            Update::Put(x.clone(), (**k).clone(), value.clone()),
                        ),
                        // Fields below a map's entry: `x[k]["status"]` (ADR 0028).
                        _ => {
                            let mut path = Vec::new();
                            let mut at = target;
                            let base = loop {
                                let ExprKind::Index(inner, key) = &at.kind else {
                                    break None;
                                };
                                if let ExprKind::Name(x) = &inner.kind {
                                    break Some((x, inner.span.clone(), key));
                                }
                                match &key.kind {
                                    ExprKind::Str(parts) => match parts.as_slice() {
                                        [StrPart::Lit(f)] => path.insert(0, f.clone()),
                                        _ => break None,
                                    },
                                    _ => break None,
                                }
                                at = inner;
                            };
                            let Some((x, span, key)) = base else {
                                not_single(self, target.span.clone());
                                return None;
                            };
                            (
                                x.clone(),
                                span,
                                Update::PutField(x.clone(), (**key).clone(), path, value.clone()),
                            )
                        }
                    },
                    _ => {
                        self.error(
                            target.span.clone(),
                            "`becomes` says what a state, or one entry of a map, is after the action, such as `x becomes …` or `x[k] becomes …`",
                        );
                        return None;
                    }
                };
                if !self.states.contains_key(&state) {
                    self.error(
                        span,
                        format!("`{state}` is not a state; only state changes after an action"),
                    );
                    return None;
                }
                let (tt, vt) = (self.infer(target, scope), self.infer(value, scope));
                if !self.unify(&tt, &vt) {
                    let (want, found) = (self.describe(&tt), self.describe(&vt));
                    self.error(
                        value.span.clone(),
                        format!("`{}` is {want}, but this is {found}", format::expr(target)),
                    );
                }
                Some(update)
            }
            Post::Fact(e) => match &e.kind {
                ExprKind::Binary(BinOp::Eq, l, r)
                    if matches!(l.kind, ExprKind::Name(_) | ExprKind::Index(..)) =>
                {
                    let (l, r) = (format::expr(l), format::expr(r));
                    self.error(
                        e.span.clone(),
                        format!(
                            "`==` compares; to say what `{l}` is after the action, write `{l} becomes {r}`"
                        ),
                    );
                    None
                }
                ExprKind::Binary(op @ (BinOp::In | BinOp::NotIn), k, m) => {
                    let ExprKind::Name(x) = &m.kind else {
                        not_single(self, e.span.clone());
                        return None;
                    };
                    if !self.states.contains_key(x) {
                        self.error(
                            m.span.clone(),
                            format!("`{x}` is not a state; only state changes after an action"),
                        );
                        return None;
                    }
                    self.infer(e, scope);
                    let is_set = matches!(self.resolve(&self.states[x]), Ty::Set(_));
                    match op {
                        BinOp::NotIn => Some(Update::Remove(x.clone(), (**k).clone())),
                        _ if is_set => Some(Update::Insert(x.clone(), (**k).clone())),
                        _ => {
                            let k = format::expr(k);
                            self.error(
                                e.span.clone(),
                                format!(
                                    "`{k} in {x}` does not say which value `{k}` should have; write `{x}[{k}] becomes …`"
                                ),
                            );
                            None
                        }
                    }
                }
                _ => {
                    not_single(self, e.span.clone());
                    None
                }
            },
        }
    }

    fn infer(&mut self, e: &Expr, scope: &Scope) -> Ty {
        match &e.kind {
            // An output of a run dependency's setup, the same for the whole run, so usable anywhere a
            // value is (ADR 0045).
            ExprKind::Read(dependency, output) if self.run_names.contains(&dependency.name) => {
                if self.output(dependency, output).is_none() {
                    return self.fresh();
                }
                let key = format!("{}.{}", dependency.name, output.name);
                if let Some(ty) = self.output_types.get(&key) {
                    return ty.clone();
                }
                let ty = self.fresh();
                self.output_types.insert(key, ty.clone());
                ty
            }
            ExprKind::Read(dependency, resource) => {
                if !scope.states {
                    self.error(
                        e.span.clone(),
                        format!(
                            "`{}.{}` cannot be used in {}",
                            dependency.name, resource.name, scope.context
                        ),
                    );
                    return self.fresh();
                }
                self.dependency_reads
                    .insert(format!("{}.{}", dependency.name, resource.name));
                // A state of a dependency imitated from a specification, as it is once the step has ended
                // (ADR 0031).
                if let Some(info) = self.spec_deps.get(&dependency.name) {
                    if let Some(ty) = info.states.get(&resource.name) {
                        return ty.clone();
                    }
                    let known = protocol::names(info.states.keys().map(String::as_str));
                    self.error(
                        resource.span.clone(),
                        format!(
                            "`{}` is not a state of `{}`; its states are {known}",
                            resource.name, dependency.name
                        ),
                    );
                    return self.fresh();
                }
                let Some(dep) = self.dependencies.iter().find(|d| d.name == dependency.name) else {
                    // A dependency whose block has a mistake is reported there.
                    if !self.dependency_names.contains(&dependency.name) {
                        self.error(
                            dependency.span.clone(),
                            format!("`{}` is not a dependency", dependency.name),
                        );
                    }
                    return self.fresh();
                };
                if !dep.resources.iter().any(|r| r.name == resource.name) {
                    let known = protocol::names(dep.resources.iter().map(|r| r.name.as_str()));
                    self.error(
                        resource.span.clone(),
                        format!(
                            "`{}` is not a resource of `{}`; its resources are {known}",
                            resource.name, dependency.name
                        ),
                    );
                    return self.fresh();
                }
                // What a queue holds: the bodies of its messages (ADR 0038).
                Ty::List(Box::new(self.fresh()))
            }
            ExprKind::Num(_) => Ty::Num,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Raw { .. } => Ty::Text,
            ExprKind::List { items, rest } => {
                if *rest {
                    self.error(
                        e.span.clone(),
                        "`...` in a list is for patterns, such as a response's `errors [{\"path\": [\"a\"], ...}, ...]`",
                    );
                }
                let elem = self.fresh();
                for item in items {
                    let ty = self.infer(item, scope);
                    if !self.unify(&elem, &ty) {
                        let (a, b) = (self.describe(&elem), self.describe(&ty));
                        self.error(
                            item.span.clone(),
                            format!("the elements of a list have one type; this list holds {a}, but this is {b}"),
                        );
                    }
                }
                Ty::List(Box::new(elem))
            }
            ExprKind::Null => self.fresh(),
            ExprKind::Object {
                spread,
                fields,
                rest,
            } => {
                if *rest {
                    self.error(
                        e.span.clone(),
                        "`...` at the end allows other fields, which only a response's `body` pattern can do",
                    );
                }
                let mut types = BTreeMap::new();
                for (i, f) in fields.iter().enumerate() {
                    if fields[..i].iter().any(|g| g.key == f.key) {
                        self.error(
                            f.key_span.clone(),
                            format!("the field \"{}\" appears twice", f.key),
                        );
                    }
                    let ty = self.infer(&f.value, scope);
                    types.insert(f.key.clone(), ty);
                }
                if let Some(x) = spread {
                    let ty = self.infer(x, scope);
                    match self.resolve(&ty) {
                        Ty::Record(r) => {
                            for (k, t) in self.fields_of(r) {
                                types.entry(k).or_insert(t);
                            }
                        }
                        other => {
                            let found = self.describe(&other);
                            self.error(
                                x.span.clone(),
                                format!(
                                    "`...` copies the fields of an object, but this is {found}"
                                ),
                            );
                        }
                    }
                }
                self.new_record(types)
            }
            ExprKind::Each(b) => {
                let body = self.binder(b, scope, "`for each`");
                Ty::List(Box::new(body))
            }
            ExprKind::Any(..) => {
                self.error(e.span.clone(), ANY_ONLY_IN_PATTERNS);
                self.fresh()
            }
            ExprKind::New(_) => {
                self.error(e.span.clone(), NEW_ONLY_FOR_HANDLES);
                self.fresh()
            }
            ExprKind::EmptySet => Ty::Set(Box::new(self.fresh())),
            ExprKind::Neg(inner) => {
                let ty = self.infer(inner, scope);
                if self.arithmetic_operand(&ty, inner, "`-`") {
                    self.deferred.push(Deferred::Ordered {
                        ty: ty.clone(),
                        negated: true,
                        span: e.span.clone(),
                    });
                }
                ty
            }
            ExprKind::Duration(..) => Ty::Duration,
            ExprKind::Size(..) => {
                self.error(
                    e.span.clone(),
                    "a size can only be used in the `service` block, as in `memory_limit = 40MiB`",
                );
                self.fresh()
            }
            ExprKind::Json(inner) => {
                let ty = self.infer(inner, scope);
                self.wire(ty, inner);
                Ty::Text
            }
            ExprKind::HmacSha256(key, text) => {
                for (x, what) in [(key, "key"), (text, "text")] {
                    let ty = self.infer(x, scope);
                    if !self.unify(&ty, &Ty::Text) {
                        let found = self.describe(&ty);
                        self.error(
                            x.span.clone(),
                            format!(
                                "`hmac_sha256` signs text with a text {what}, but this is {found}"
                            ),
                        );
                    }
                }
                Ty::Text
            }
            ExprKind::Convert(inner, form) => {
                let want = match form {
                    Form::Seconds => Ty::Duration,
                    Form::UnixSeconds => Ty::Time,
                };
                let ty = self.infer(inner, scope);
                if !self.unify(&ty, &want) {
                    let (want_s, found) = (self.describe(&want), self.describe(&ty));
                    let mut msg =
                        format!("`{}` converts {want_s}, but this is {found}", form.as_str());
                    if let Some(other) = match self.resolve(&ty) {
                        Ty::Time => Some(Form::UnixSeconds),
                        Ty::Duration => Some(Form::Seconds),
                        _ => None,
                    } {
                        msg.push_str(&format!(
                            "; {found} is converted with `{}({})`",
                            other.as_str(),
                            format::expr(inner)
                        ));
                    }
                    self.error(e.span.clone(), msg);
                    self.failed_as.push(e.span.clone());
                }
                Ty::Num
            }
            ExprKind::Str(parts) => {
                for p in parts {
                    if let StrPart::Interp(inner) = p {
                        let ty = self.infer(inner, scope);
                        self.wire(ty, inner);
                    }
                }
                Ty::Text
            }
            ExprKind::EmptyMap => {
                let (k, v) = (self.fresh(), self.fresh());
                Ty::Map(Box::new(k), Box::new(v))
            }
            ExprKind::Name(n) => {
                if let Some(t) = scope.params.get(n) {
                    return t.clone();
                }
                if let Some(t) = scope.bindings.and_then(|b| b.get(n)) {
                    self.used.insert(n.clone());
                    return t.clone();
                }
                if let Some(t) = self.states.get(n) {
                    if scope.states {
                        if n == NOW {
                            self.uses_time = true;
                        }
                        return t.clone();
                    }
                    self.error(
                        e.span.clone(),
                        format!("`{n}` cannot be used in {}", scope.context),
                    );
                    return self.fresh();
                }
                let msg = if self.randoms.contains_key(n) {
                    format!(
                        "`{n}` is a `random` definition, not a value; draw from it with an argument such as `x from {n}`"
                    )
                } else {
                    format!("`{n}` is not defined")
                };
                self.error(e.span.clone(), msg);
                self.fresh()
            }
            ExprKind::Count(inner) => {
                let ty = self.infer(inner, scope);
                if self.element(&ty).is_none() {
                    let found = self.describe(&ty);
                    self.error(
                        inner.span.clone(),
                        format!("`count` needs a map or a set, but this is {found}"),
                    );
                }
                Ty::Num
            }
            ExprKind::Index(m, k) => {
                let mt = self.infer(m, scope);
                let kt = self.infer(k, scope);
                // A field of an object, by its name written out; an element of a list, by its position.
                let field_name = match &k.kind {
                    ExprKind::Str(parts) => match parts.as_slice() {
                        [StrPart::Lit(s)] => Some(s.clone()),
                        [] => Some(String::new()),
                        _ => None,
                    },
                    _ => None,
                };
                match (self.resolve(&mt), &field_name) {
                    (Ty::Record(r), Some(f)) => return self.field(r, f),
                    (Ty::Record(_), None) => {
                        self.error(
                            k.span.clone(),
                            "a field of an object is named in quotes, such as `order[\"items\"]`",
                        );
                        return self.fresh();
                    }
                    (Ty::List(elem), _) => {
                        if !self.unify(&kt, &Ty::Num) {
                            let found = self.describe(&kt);
                            self.error(
                                k.span.clone(),
                                format!(
                                    "a list's elements are numbered from 0, but this is {found}"
                                ),
                            );
                        }
                        return *elem;
                    }
                    (Ty::Var(_), Some(f)) => {
                        let object = self.new_record(BTreeMap::new());
                        self.unify(&mt, &object);
                        let Ty::Record(r) = object else {
                            unreachable!()
                        };
                        return self.field(r, f);
                    }
                    _ => {}
                }
                let (key, value) = (self.fresh(), self.fresh());
                let map = Ty::Map(Box::new(key.clone()), Box::new(value.clone()));
                if !self.unify(&mt, &map) {
                    let found = self.describe(&mt);
                    self.error(
                        m.span.clone(),
                        format!("only a map can be indexed, but this is {found}"),
                    );
                } else if !self.unify(&kt, &key) {
                    let (want, found) = (self.describe(&key), self.describe(&kt));
                    self.error(
                        k.span.clone(),
                        format!("this map's keys are {want}, but this is {found}"),
                    );
                }
                value
            }
            ExprKind::Not(inner) => {
                self.condition(inner, scope, "`not`");
                Ty::Bool
            }
            ExprKind::All(b) => {
                let body = self.binder(b, scope, "`for each`");
                self.condition_type(&body, &b.body, "`all`");
                Ty::Bool
            }
            ExprKind::Sum(b) => {
                let body = self.binder(b, scope, "`for each`");
                if !self.unify(&body, &Ty::Num) {
                    let found = self.describe(&body);
                    self.error(
                        b.body.span.clone(),
                        format!("`sum` needs integers, but this is {found}"),
                    );
                }
                Ty::Num
            }
            ExprKind::Binary(op, l, r) => {
                match op {
                    BinOp::And | BinOp::Or => {
                        let word = format!("`{}`", op.as_str());
                        self.condition(l, scope, &word);
                        self.condition(r, scope, &word);
                    }
                    BinOp::Eq | BinOp::Ne => {
                        let (lt, rt) = (self.infer(l, scope), self.infer(r, scope));
                        if !self.unify(&lt, &rt) {
                            let (a, b) = (self.describe(&lt), self.describe(&rt));
                            self.error(e.span.clone(), format!("cannot compare {a} with {b}"));
                        }
                    }
                    BinOp::In | BinOp::NotIn
                        if matches!(&r.kind, ExprKind::Name(n) if self.randoms.contains_key(n)
                            && !scope.params.contains_key(n)
                            && !self.states.contains_key(n)) =>
                    {
                        // Membership: whether a value is one the definition can draw (ADR 0028).
                        let ExprKind::Name(n) = &r.kind else {
                            unreachable!()
                        };
                        let i = self.randoms[n];
                        self.static_uses.push((i, r.span.clone(), "`in`"));
                        let lt = self.infer(l, scope);
                        let want = self.random_types[i].clone();
                        if !self.unify(&lt, &want) {
                            let (a, b) = (self.describe(&want), self.describe(&lt));
                            self.error(l.span.clone(), format!("`{n}` draws {a}, but this is {b}"));
                        }
                    }
                    BinOp::In | BinOp::NotIn => {
                        let (lt, rt) = (self.infer(l, scope), self.infer(r, scope));
                        match self.element(&rt) {
                            None => {
                                let found = self.describe(&rt);
                                self.error(
                                    r.span.clone(),
                                    format!(
                                        "`{}` needs a map or a set on its right, but this is {found}",
                                        op.as_str()
                                    ),
                                );
                            }
                            Some(key) => {
                                if !self.unify(&lt, &key) {
                                    let what = if matches!(self.resolve(&rt), Ty::Set(_)) {
                                        "this set's elements"
                                    } else {
                                        "this map's keys"
                                    };
                                    let (want, found) = (self.describe(&key), self.describe(&lt));
                                    self.error(
                                        l.span.clone(),
                                        format!("{what} are {want}, but this is {found}"),
                                    );
                                }
                            }
                        }
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let word = format!("`{}`", op.as_str());
                        let (lt, rt) = (self.infer(l, scope), self.infer(r, scope));
                        let ok = self.arithmetic_operand(&lt, l, &word)
                            & self.arithmetic_operand(&rt, r, &word);
                        if ok && !self.unify(&lt, &rt) {
                            let (a, b) = (self.describe(&lt), self.describe(&rt));
                            self.error(e.span.clone(), format!("cannot compare {a} with {b}"));
                        } else if ok {
                            self.deferred.push(Deferred::Ordered {
                                ty: lt,
                                negated: false,
                                span: e.span.clone(),
                            });
                        }
                    }
                    BinOp::Add | BinOp::Sub | BinOp::Mul => {
                        let word = format!("`{}`", op.as_str());
                        let lt = self.infer(l, scope);
                        let rt = self.infer(r, scope);
                        let ok = self.arithmetic_operand(&lt, l, &word)
                            & self.arithmetic_operand(&rt, r, &word);
                        if !ok {
                            return Ty::Num;
                        }
                        let res = self.fresh();
                        let d = Deferred::Arith {
                            op: *op,
                            l: lt,
                            r: rt,
                            res: res.clone(),
                            span: e.span.clone(),
                            operands: (l.span.clone(), r.span.clone()),
                        };
                        if !self.arith(&d, false) {
                            self.deferred.push(d);
                        }
                        return res;
                    }
                }
                Ty::Bool
            }
        }
    }

    /// Checks `all(…)`, `sum(…)` or a list of values: the name ranges over a map's keys, a set's elements
    /// or a list's elements. Returns the type of the body.
    fn binder(&mut self, b: &Binder, scope: &Scope, word: &str) -> Ty {
        let collection = self.infer(&b.collection, scope);
        let element = match self.element(&collection) {
            Some(t) => t,
            None => {
                let found = self.describe(&collection);
                self.error(
                    b.collection.span.clone(),
                    format!("{word} needs a map, a set or a list after `in`, but this is {found}"),
                );
                self.fresh()
            }
        };
        let n = &b.name.name;
        if scope.params.contains_key(n)
            || scope.bindings.is_some_and(|m| m.contains_key(n))
            || self.states.contains_key(n)
            || self.randoms.contains_key(n)
        {
            self.error(
                b.name.span.clone(),
                format!("`{n}` is already defined; choose another name for each element"),
            );
        }
        let mut params = scope.params.clone();
        params.insert(n.clone(), element);
        let inner = Scope {
            params: &params,
            bindings: scope.bindings,
            states: scope.states,
            context: scope.context,
        };
        if let Some(f) = &b.filter {
            self.condition(f, &inner, "`if`");
        }
        self.infer(&b.body, &inner)
    }

    fn condition_type(&mut self, ty: &Ty, e: &Expr, word: &str) {
        if !self.unify(ty, &Ty::Bool) {
            let found = self.describe(ty);
            self.error(
                e.span.clone(),
                format!("{word} needs a condition, but this is {found}"),
            );
        }
    }

    /// Notes a value that is sent or matched on the wire, which must not be a time or a duration.
    fn wire(&mut self, ty: Ty, e: &Expr) {
        self.deferred.push(Deferred::Wire {
            ty,
            expr: e.clone(),
        });
    }

    /// Checks the duration after `within` (ADR 0030).
    fn duration(&mut self, e: &Expr, scope: &Scope) {
        let ty = self.infer(e, scope);
        if !self.unify(&ty, &Ty::Duration) {
            let found = self.describe(&ty);
            let msg = if self.resolve(&ty) == Ty::Num {
                format!(
                    "`within` needs a duration, but this is {found}; write its unit, such as `50ms`"
                )
            } else {
                format!("`within` needs a duration, such as `50ms`, but this is {found}")
            };
            self.error(e.span.clone(), msg);
        }
    }

    fn condition(&mut self, e: &Expr, scope: &Scope, word: &str) {
        let ty = self.infer(e, scope);
        if !self.unify(&ty, &Ty::Bool) {
            let found = self.describe(&ty);
            self.error(
                e.span.clone(),
                format!("{word} needs a condition, but this is {found}"),
            );
        }
    }
}
