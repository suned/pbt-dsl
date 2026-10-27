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
    Invariant {
        name: Ident,
        body: Block,
    },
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
    Layer { dir: Expr, at: Expr },
    Workdir(Expr),
    Command(Expr),
    Env { name: Ident, value: Expr },
    Port { name: Ident, number: Expr },
    ReadyTimeout(Expr),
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
            EntryKind::Port { .. } => "port",
            EntryKind::ReadyTimeout(_) => "ready_timeout",
        }
    }
}

/// `<name> from <random>` in an action's header.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub from: Ident,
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

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Request(Request),
    Expect(Expect),
    When(Expr, Expect),
    Otherwise(Expect),
    Afterwards(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub protocol: Ident,
    pub form: RequestForm,
    pub port: Ident,
}

/// The protocol-specific part of a request.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestForm {
    Http {
        method: Ident,
        path: Expr,
        body: Option<Expr>,
    },
}

/// `expect <field> <expr>, …`
#[derive(Debug, Clone, PartialEq)]
pub struct Expect {
    pub fields: Vec<(Ident, Expr)>,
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Str(Vec<StrPart>),
    Num(i64),
    Name(String),
    EmptyMap,
    Count(Box<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    List(Vec<Expr>),
    Duration(u64, DurationUnit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationUnit {
    Ms,
    S,
    M,
}

impl DurationUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            DurationUnit::Ms => "ms",
            DurationUnit::S => "s",
            DurationUnit::M => "m",
        }
    }

    pub fn millis(self) -> u64 {
        match self {
            DurationUnit::Ms => 1,
            DurationUnit::S => 1_000,
            DurationUnit::M => 60_000,
        }
    }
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
}

impl BinOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BinOp::Or => "or",
            BinOp::And => "and",
            BinOp::Eq => "=",
            BinOp::Ne => "!=",
            BinOp::In => "in",
            BinOp::NotIn => "not in",
        }
    }

    /// Binding strength: higher binds tighter.
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::Or => 1,
            BinOp::And => 2,
            BinOp::Eq | BinOp::Ne | BinOp::In | BinOp::NotIn => 4,
        }
    }
}

/// Words that cannot be used as names.
pub const KEYWORDS: &[&str] = &[
    "service",
    "port",
    "state",
    "random",
    "action",
    "invariant",
    "request",
    "on",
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
    "count",
    "text",
    "matching",
];
