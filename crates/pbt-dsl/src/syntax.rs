//! The syntax tree of a specification (ADR 0012). Every node carries the byte range it was parsed from, so
//! that errors can point at it. Comments on lines of their own are kept with the next declaration or line,
//! so that the formatter can put them back.

/// A byte range in the source.
pub type Span = std::ops::Range<usize>;

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub items: Vec<Item>,
    /// Comments after the last declaration.
    pub trailing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub comments: Vec<String>,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Service {
        name: Ident,
        entries: Vec<ServiceEntry>,
        /// Comments before the closing brace.
        trailing: Vec<String>,
    },
    /// `protocol <name> { <setting> = <value> … }`: the settings of a protocol (ADR 0032).
    Protocol {
        name: Ident,
        settings: Vec<SettingLine>,
        /// Comments before the closing brace.
        trailing: Vec<String>,
    },
    /// `dependency <name> { imitate <imitation> at "<host>:<port>" … }`: infrastructure the service uses,
    /// imitated by the framework (ADR 0038, 0040).
    Dependency(Box<Dependency>),
    State {
        name: Ident,
        init: Expr,
    },
    Random {
        name: Ident,
        sources: Vec<Source>,
    },
    Action {
        name: Ident,
        params: Vec<Param>,
        body: Block,
    },
    /// `let <name> = <expression>`: a name for an expression, which stands for it wherever it is used
    /// (ADR 0054).
    Let {
        name: Ident,
        value: Expr,
    },
    /// Conditions on the model, one per line, checked after every action (ADR 0019).
    Invariant {
        name: Ident,
        conditions: Vec<Condition>,
        /// Comments before the closing brace.
        trailing: Vec<String>,
    },
}

/// A `dependency` block: imitated (ADR 0038), or run from its own image (ADR 0045).
#[derive(Debug, Clone, PartialEq)]
pub struct Dependency {
    pub name: Ident,
    /// What plays it: the line at its head and what follows.
    pub plays: Plays,
    /// Where the service reaches it in a VM, after `at`: `"<host>:<port>"`. A dependency imitated from a
    /// specification has none: the framework places its ports (ADR 0062).
    pub at: Option<Expr>,
    /// Comments before the closing brace.
    pub trailing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Plays {
    /// `imitate <imitation> at …`, then the imitation's settings and resources (ADR 0038).
    Imitate {
        imitation: Ident,
        entries: Vec<BlockEntry>,
    },
    /// `specification "<file>" at …`, then a value for each `setting` the specification in the file declares
    /// (ADR 0031).
    Spec {
        file: Expr,
        settings: Vec<SettingLine>,
    },
    /// `run "<image>" at …`, then the entries of a `service` block that say what runs, and a `setup`
    /// block (ADR 0045). A file has at most one; a run of several specifications gives a dependency they
    /// share each one's, in the order they are named (ADR 0063).
    Run {
        image: Expr,
        entries: Vec<ServiceEntry>,
        setups: Vec<Setup>,
    },
}

/// `setup { … }` in a run dependency: a program run once, before any service starts, which creates the
/// dependency's resources and writes its outputs (ADR 0045).
#[derive(Debug, Clone, PartialEq)]
pub struct Setup {
    pub comments: Vec<String>,
    pub entries: Vec<ServiceEntry>,
    /// The `output <name>` lines.
    pub outputs: Vec<OutputLine>,
    /// Comments before the closing brace.
    pub trailing: Vec<String>,
    pub span: Span,
}

/// `output <name>` in a `setup` block.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputLine {
    pub comments: Vec<String>,
    pub name: Ident,
}

/// `platform <name> { … }` in a `service` block: how the service runs and is reached (ADR 0043).
#[derive(Debug, Clone, PartialEq)]
pub struct Platform {
    pub name: Ident,
    pub entries: Vec<BlockEntry>,
    /// Comments before the closing brace.
    pub trailing: Vec<String>,
}

/// A line of a `dependency` block after `imitate`, or of a `platform` block: a setting, or a resource.
#[derive(Debug, Clone, PartialEq)]
pub enum BlockEntry {
    Setting(SettingLine),
    Resource(ResourceBlock),
}

/// `<kind> <name> { <setting> = <value> … }` in a `dependency` or `platform` block; `<kind> <name>` for one
/// without settings, and `<kind> <name> = <value>` for one that one value defines (ADR 0043).
#[derive(Debug, Clone, PartialEq)]
pub struct ResourceBlock {
    pub comments: Vec<String>,
    pub kind: Ident,
    pub name: Ident,
    /// The value after `=`.
    pub value: Option<Expr>,
    pub settings: Vec<SettingLine>,
    /// Comments before the closing brace.
    pub trailing: Vec<String>,
}

/// One line of an invariant.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub comments: Vec<String>,
    pub expr: Expr,
}

/// One line of a `protocol` block: `<setting> = <value>`.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingLine {
    pub comments: Vec<String>,
    pub name: Ident,
    pub value: Expr,
}

/// One line of a `service` block: how the service is set up (ADR 0013).
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceEntry {
    pub comments: Vec<String>,
    pub kind: EntryKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EntryKind {
    Image(Expr),
    Layer {
        dir: Expr,
        at: Expr,
    },
    Workdir(Expr),
    Command(Expr),
    Env {
        name: Ident,
        value: Expr,
    },
    /// How the service runs and is reached (ADR 0043).
    Platform(Platform),
    ReadyTimeout(Expr),
    /// A hard limit on the service's memory (ADR 0030).
    MemoryLimit(Expr),
    /// `setting <name>`: a value the user of the specification gives, when it imitates this service as a
    /// dependency (ADR 0031).
    Setting(Ident),
}

impl EntryKind {
    /// The entry's word, as written.
    pub fn word(&self) -> &'static str {
        match self {
            EntryKind::Image(_) => "image",
            EntryKind::Layer { .. } => "layer",
            EntryKind::Workdir(_) => "workdir",
            EntryKind::Command(_) => "command",
            EntryKind::Env { .. } => "env",
            EntryKind::Platform(_) => "platform",
            EntryKind::ReadyTimeout(_) => "ready_timeout",
            EntryKind::MemoryLimit(_) => "memory_limit",
            EntryKind::Setting(_) => "setting",
        }
    }
}

/// `<name> from <generator> or …` in an action's header: the name of a `random` definition, or
/// generators written in place (ADR 0028).
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub from: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    /// Comments before the closing brace.
    pub trailing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub comments: Vec<String>,
    pub kind: StmtKind,
    pub span: Span,
}

/// How a client ends a subscription: with the protocol's own end, or by going away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Close,
    Disconnect,
}

impl Closing {
    /// The word after the protocol.
    pub fn word(self) -> &'static str {
        match self {
            Closing::Close => "close",
            Closing::Disconnect => "disconnect",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `do <protocol> …`: a request to the service (ADR 0032, 0039).
    Request(Request),
    /// `do <protocol> close <handle>`: ends a subscription from the client's side, in place of a request
    /// (ADR 0034, 0040); or `do <protocol> disconnect <handle>`, which closes its connection without ending
    /// it first, as a client that goes away does (ADR 0048).
    Close(Ident, Expr, Closing),
    /// `do clock advance <duration>`: moves time forward (ADR 0039).
    Advance(Expr),
    /// `do <imitation> <operation> … [to|from <dependency>.<resource>] [with …]`: an operation of an
    /// imitated dependency (ADR 0038, 0040).
    Operation(Operation),
    /// `expect response …`: what came back from the action's `do` line (ADR 0040).
    Expect(Expect),
    /// An `expect` line for an effect (ADR 0021).
    Effect(Box<Effect>),
    When(Expr, Outcome),
    Otherwise(Outcome),
    Afterwards(Post),
    /// `for each <name> in <collection> [if <condition>] { … }`: the `expect` and `afterwards` lines in its
    /// braces, once for each element (ADR 0040).
    ForEach(Each, Block),
    /// `{ … } or { … }`: alternative outcomes, of which what happened must be one (ADR 0031).
    Alternatives(Vec<Block>),
    /// `let <name> = <expression>`: a name for an expression, for the lines after it in its block
    /// (ADR 0054).
    Let(Ident, Expr),
}

/// What follows a rule's `->`: one `expect response` line, or a block with an `expect response` line,
/// effect lines and `afterwards` lines that apply only when the rule matched (ADR 0015, 0021).
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Line(Expect),
    Block(Block),
    /// `{ … } or { … }`: alternative outcomes (ADR 0031).
    Alternatives(Vec<Block>),
}

/// An `afterwards` line.
#[derive(Debug, Clone, PartialEq)]
pub enum Post {
    /// `<target> becomes <value>`: the target, after the action, has the value the expression had before it.
    Becomes(Expr, Expr),
    /// `<target> becomes <value>` in a `for each` block: one such line for each element (ADR 0038, 0040).
    /// The parser writes the block; the checker gives each of its lines the block's `for each`.
    BecomesEach(Expr, Expr, Box<Each>),
    /// A statement about the state after the action, such as `k not in x`.
    Fact(Expr),
}

/// `do <protocol> <head> to <service>.<port> [with <field> <value>, …]` (ADR 0032, 0039, 0040). The head
/// is read from the protocol's declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub protocol: Ident,
    pub head: Vec<HeadArg>,
    /// The service, or a dependency run from an image, which has one address and so no port (ADR 0045).
    pub service: Ident,
    pub port: Option<Ident>,
    pub with: Vec<(Ident, Expr)>,
}

/// `<imitation> <name> <head> [to|from <dependency>.<resource>] [with <field> <value>, …]`: an operation of
/// an imitated dependency after `do`, or, after `expect`, what the service did to it (ADR 0038, 0040). The
/// head is read against the imitation's declaration by the checker: each part is a value, or `new <name>`.
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    pub imitation: Ident,
    pub name: Ident,
    pub head: Vec<Expr>,
    pub place: Option<Place>,
    pub with: Vec<(Ident, Expr)>,
}

/// `to <dependency>.<resource>` or `from <dependency>.<resource>` (ADR 0040).
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// `to` or `from`.
    pub word: Ident,
    pub dependency: Ident,
    pub resource: Ident,
}

/// A part of a request's head: a word of a fixed set, or a value.
#[derive(Debug, Clone, PartialEq)]
pub enum HeadArg {
    Word(Ident),
    Expr(Expr),
}

/// `expect response [within <duration>] [with <field> <expr>, …]` (ADR 0040)
#[derive(Debug, Clone, PartialEq)]
pub struct Expect {
    pub fields: Vec<(Ident, Expr)>,
    /// The longest the request may take (ADR 0030).
    pub within: Option<Expr>,
    /// The conditions after the line's `any`s, joined with `and`, which the parser collects (ADR 0042).
    pub where_: Option<Expr>,
}

/// An `expect` line for something the service does outside its response (ADR 0021), with an optional
/// bound on when it happens (ADR 0030) and the conditions after its patterns' `any`s, joined with `and`
/// (ADR 0042). `each` is set by the checker for a line in a `for each` block, which makes it one line for
/// each element (ADR 0034, 0040).
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub kind: EffectKind,
    pub within: Option<Expr>,
    pub where_: Option<Expr>,
    pub each: Option<Box<Each>>,
    /// `eventually` before the line: what it matches may come after later steps (ADR 0052), with where
    /// the word is.
    pub eventually: Option<Span>,
    /// `-> { … }` after an `eventually` line: what the receiver does each time it comes (ADR 0052).
    pub block: Option<Block>,
}

/// `for each <name> in <collection> [if <condition>]` before a block of lines (ADR 0034, 0040).
#[derive(Debug, Clone, PartialEq)]
pub struct Each {
    pub name: Ident,
    pub collection: Expr,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EffectKind {
    /// `expect file <created|changed|deleted> at <path> [with contents <value>]`
    File {
        change: pbt_runner::FileChange,
        path: Expr,
        contents: Option<Expr>,
    },
    /// `expect http <METHOD> <path> to <destination> [from <sender>] [with <field> <value>, …] [answered
    /// with <field> <pattern>, …]`, or, in a dependency's specification, `expect http <METHOD> "<URL>"`
    /// without `to` (ADR 0021, 0031, 0052). The destination is an address, `"<host>:<port>"`, or a port,
    /// `<service>.<port>` or `<dependency>.<port>`, read as `ExprKind::Read`.
    Http {
        method: Ident,
        path: Expr,
        destination: Option<Expr>,
        from: Option<Ident>,
        fields: Vec<(Ident, Expr)>,
        /// What the service got back, after `answered with` (ADR 0031).
        answered: Vec<(Ident, Expr)>,
    },
    /// `expect connection to <destination> [with contents <value>]`
    Connection {
        destination: Expr,
        contents: Option<Expr>,
    },
    /// `expect event on <handle> [with <field> <pattern>, …]`: an event on an open subscription (ADR 0034).
    Event {
        handle: Expr,
        fields: Vec<(Ident, Expr)>,
    },
    /// `expect end on <handle> [with <field> <pattern>, …]`: the service ended a subscription (ADR 0034).
    End {
        handle: Expr,
        fields: Vec<(Ident, Expr)>,
    },
    /// `expect <imitation> <observation> … to <dependency>.<resource> [with <field> <pattern>, …]`: what the
    /// service did to an imitated dependency (ADR 0038, 0040).
    Dependency(Box<Operation>),
}

/// One alternative of a `random` definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub kind: SourceKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceKind {
    Earlier(Ident),
    Text,
    /// The regular expression as written between the slashes, and where it is.
    Matching(String, Span),
    /// `integer between <lo> and <hi>`, both included.
    Integer(i64, i64),
    /// `duration between <lo> and <hi>`, both included, as written (ADR 0020).
    Duration((i64, DurationUnit), (i64, DurationUnit)),
    /// `one of <state>`: something that is `in` the state.
    OneOf(Ident),
    /// `text with length between <lo> and <hi>`, in characters (ADR 0028).
    TextLength(i64, i64),
    /// A literal, which draws itself: text without `{…}`, an integer, `true`, `false` or `null`.
    Literal(Expr),
    /// `absent`, as a field's value only: the field is left out.
    Absent,
    /// Another `random` definition, by name.
    Ref(Ident),
    /// `invalid <random>`: a value one change away from one of the definition's.
    Invalid(Ident),
    /// `{...<random>, "<field>": <generator> or …, …}`: an object.
    Object {
        spread: Option<Ident>,
        fields: Vec<GenField>,
    },
    /// `list of <generator> [unique [by "<field>"]] with length between <lo> and <hi>`.
    List {
        element: Box<Source>,
        unique: Option<Unique>,
        lo: i64,
        hi: i64,
    },
}

/// A field of an object generator, with its alternatives.
#[derive(Debug, Clone, PartialEq)]
pub struct GenField {
    pub key: String,
    pub key_span: Span,
    pub alts: Vec<Source>,
}

/// Which elements of a list must differ: whole elements, or their values in one field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unique {
    Whole,
    By(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Str(Vec<StrPart>),
    /// `"""…"""`: text without escapes or interpolation, which may span lines, with the indentation its
    /// lines have in common removed (ADR 0033). `lines` holds where each of its lines starts in the source.
    Raw {
        text: String,
        lines: Vec<usize>,
    },
    Num(i64),
    Bool(bool),
    Null,
    Name(String),
    EmptyMap,
    EmptySet,
    Neg(Box<Expr>),
    /// A JSON object. With `spread`, written `...<value>` first, it has that object's fields too, which
    /// the fields written replace (ADR 0028). With `rest`, written `...` last, a pattern allows other fields.
    Object {
        spread: Option<Box<Expr>>,
        fields: Vec<Field>,
        rest: bool,
    },
    /// `any <name> [where <condition>]` in a response pattern: matches any value and gives it the name,
    /// if the condition holds (ADR 0042).
    Any(Ident, Option<Box<Expr>>),
    /// `new <name>` where a step creates a handle: names the thing created (ADR 0040).
    New(Ident),
    /// `count(<value>)`.
    Count(Box<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// A list. With `rest`, written `...` last, a pattern matches a list that starts with these elements
    /// (ADR 0033).
    List {
        items: Vec<Expr>,
        rest: bool,
    },
    Duration(u64, DurationUnit),
    /// An amount of memory, such as `40MiB` (ADR 0030).
    Size(u64, SizeUnit),
    /// `seconds(<duration>)` or `unix_seconds(<time>)`: a time or a duration in the form a service uses
    /// (ADR 0020, 0040).
    Convert(Box<Expr>, Form),
    /// `all(<body> for each <name> in <collection>)`: the condition holds for every key of a map or element of
    /// a set or a list (ADR 0019, 0040).
    All(Box<Binder>),
    /// `sum(<body> for each <name> in <collection>)`: the integers added up.
    Sum(Box<Binder>),
    /// `[<body> for each <name> in <collection>]`: the list of the body's values (ADR 0028).
    Each(Box<Binder>),
    /// `<dependency>.<resource>`: what an imitated dependency holds of a resource (ADR 0038); also a state
    /// or a `random` of a dependency imitated from its specification, or a port, `<service>.<port>`
    /// (ADR 0031).
    Read(Ident, Box<Ident>),
    /// `json(<value>)`: the text of a JSON value, compact (ADR 0031).
    Json(Box<Expr>),
    /// `hmac_sha256(<key>, <text>)`: the lowercase hex HMAC-SHA256 of the text's UTF-8 bytes (ADR 0031).
    HmacSha256(Box<Expr>, Box<Expr>),
}

/// The body of `[…]`, `sum(…)` or `all(…)`, with the name `for each` binds, what the name ranges over, and
/// the condition after `if` that elements must meet to count (ADR 0034, 0040).
#[derive(Debug, Clone, PartialEq)]
pub struct Binder {
    pub body: Expr,
    pub name: Ident,
    pub collection: Expr,
    pub filter: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DurationUnit {
    Ms,
    S,
    M,
    H,
}

impl DurationUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            DurationUnit::Ms => "ms",
            DurationUnit::S => "s",
            DurationUnit::M => "m",
            DurationUnit::H => "h",
        }
    }

    pub fn millis(self) -> u64 {
        match self {
            DurationUnit::Ms => 1,
            DurationUnit::S => 1_000,
            DurationUnit::M => 60_000,
            DurationUnit::H => 3_600_000,
        }
    }
}

/// The unit of a size (ADR 0030). Binary units only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SizeUnit {
    B,
    KiB,
    MiB,
    GiB,
}

impl SizeUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            SizeUnit::B => "B",
            SizeUnit::KiB => "KiB",
            SizeUnit::MiB => "MiB",
            SizeUnit::GiB => "GiB",
        }
    }

    pub fn bytes(self) -> u64 {
        match self {
            SizeUnit::B => 1,
            SizeUnit::KiB => 1 << 10,
            SizeUnit::MiB => 1 << 20,
            SizeUnit::GiB => 1 << 30,
        }
    }
}

/// The form a time or a duration takes on the wire, as an operation's name (ADR 0020, 0040).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// A duration as an integer of seconds.
    Seconds,
    /// A time as an integer of seconds since the Unix epoch.
    UnixSeconds,
}

impl Form {
    pub fn as_str(self) -> &'static str {
        match self {
            Form::Seconds => "seconds",
            Form::UnixSeconds => "unix_seconds",
        }
    }
}

/// The current time of a test case, a built-in state (ADR 0020).
pub const NOW: &str = "now";

/// A field of a JSON object.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub key: String,
    pub key_span: Span,
    pub value: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StrPart {
    Lit(String),
    Interp(Expr),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    In,
    NotIn,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
}

impl BinOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BinOp::Or => "or",
            BinOp::And => "and",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::In => "in",
            BinOp::NotIn => "not in",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
        }
    }

    /// Binding strength: higher binds tighter.
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::Or => 1,
            BinOp::And => 2,
            BinOp::Eq
            | BinOp::Ne
            | BinOp::In
            | BinOp::NotIn
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge => 4,
            BinOp::Add | BinOp::Sub => 5,
            BinOp::Mul => 6,
        }
    }
}

/// Words that cannot be used as names.
pub const KEYWORDS: &[&str] = &[
    "service",
    "protocol",
    "platform",
    "state",
    "random",
    "action",
    "invariant",
    "let",
    "dependency",
    "imitate",
    "do",
    "on",
    "to",
    "when",
    "otherwise",
    "expect",
    "afterwards",
    "from",
    "earlier",
    "or",
    "and",
    "not",
    "in",
    "empty",
    "map",
    "for",
    "each",
    "text",
    "matching",
    "becomes",
    "any",
    "new",
    "if",
    "where",
    "within",
    "eventually",
    "answered",
    "true",
    "false",
    "null",
    "now",
    "absent",
    "invalid",
];
