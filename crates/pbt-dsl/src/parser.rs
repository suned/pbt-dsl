//! A recursive-descent parser for the version 1 grammar (ADR 0012). It stops at the first error.

use crate::diag::Diagnostic;
use crate::lexer::{StrTok, Tok, Token, lex};
use crate::protocol::{self, Declaration, HeadPart};
use crate::syntax::*;

pub fn parse(src: &str) -> std::result::Result<File, Diagnostic> {
    let tokens = lex(src)?;
    // A line that starts with a dependency's name is about it (ADR 0038), wherever it is declared.
    let dependencies = tokens
        .windows(2)
        .filter_map(|w| match (&w[0].tok, &w[1].tok) {
            (Tok::Ident(d), Tok::Ident(name)) if d == "dependency" => Some(name.clone()),
            _ => None,
        })
        .collect();
    let mut p = Parser::new(src, tokens);
    p.dependencies = dependencies;
    p.file()
}

pub(crate) struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    /// The names of the file's dependencies.
    dependencies: Vec<String>,
}

type Result<T> = std::result::Result<T, Diagnostic>;

impl<'a> Parser<'a> {
    fn new(src: &'a str, tokens: Vec<Token>) -> Self {
        Parser {
            src,
            tokens,
            pos: 0,
            dependencies: Vec::new(),
        }
    }

    pub(crate) fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].tok
    }

    fn next(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        t
    }

    /// The end of the previous token.
    fn prev_end(&self) -> usize {
        if self.pos == 0 {
            0
        } else {
            self.tokens[self.pos - 1].span.end
        }
    }

    pub(crate) fn is_word(&self, word: &str) -> bool {
        matches!(&self.peek().tok, Tok::Ident(w) if w == word)
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let found = self.is_word(word);
        if found {
            self.next();
        }
        found
    }

    pub(crate) fn expect_word(&mut self, word: &str) -> Result<Span> {
        if self.is_word(word) {
            Ok(self.next().span)
        } else {
            Err(self.unexpected(&format!("`{word}`")))
        }
    }

    fn expect_tok(&mut self, tok: Tok, what: &str) -> Result<Span> {
        if self.peek().tok == tok {
            Ok(self.next().span)
        } else {
            Err(self.unexpected(what))
        }
    }

    pub(crate) fn unexpected(&self, wanted: &str) -> Diagnostic {
        let t = self.peek();
        let found = match &t.tok {
            Tok::Eof => "the end of the file".to_string(),
            _ => format!("`{}`", &self.src[t.span.clone()]),
        };
        Diagnostic::new(t.span.clone(), format!("expected {wanted}, found {found}"))
    }

    /// A name, which must not be a keyword.
    pub(crate) fn ident(&mut self, what: &str) -> Result<Ident> {
        match &self.peek().tok {
            Tok::Ident(w) if KEYWORDS.contains(&w.as_str()) => Err(Diagnostic::new(
                self.peek().span.clone(),
                format!("`{w}` is a keyword and cannot be used as {what}"),
            )),
            Tok::Ident(w) => {
                let name = w.clone();
                let span = self.next().span;
                Ok(Ident { name, span })
            }
            _ => Err(self.unexpected(what)),
        }
    }

    fn comments(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        while let Tok::Comment(text) = &self.peek().tok {
            out.push(text.clone());
            self.next();
        }
        out
    }

    fn file(&mut self) -> Result<File> {
        let mut items = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::Eof {
                return Ok(File {
                    items,
                    trailing: comments,
                });
            }
            let start = self.peek().span.start;
            let kind = self.item()?;
            items.push(Item {
                comments,
                kind,
                span: start..self.prev_end(),
            });
        }
    }

    fn item(&mut self) -> Result<ItemKind> {
        if self.eat_word("service") {
            let name = self.ident("a service name")?;
            self.expect_tok(Tok::LBrace, "`{`")?;
            let mut entries = Vec::new();
            loop {
                let comments = self.comments();
                if self.peek().tok == Tok::RBrace {
                    self.next();
                    return Ok(ItemKind::Service {
                        name,
                        entries,
                        trailing: comments,
                    });
                }
                let start = self.peek().span.start;
                let kind = self.service_entry()?;
                entries.push(ServiceEntry {
                    comments,
                    kind,
                    span: start..self.prev_end(),
                });
            }
        } else if self.eat_word("protocol") {
            let name = self.ident("a protocol")?;
            self.expect_tok(Tok::LBrace, "`{`")?;
            let mut settings = Vec::new();
            loop {
                let comments = self.comments();
                if self.peek().tok == Tok::RBrace {
                    self.next();
                    return Ok(ItemKind::Protocol {
                        name,
                        settings,
                        trailing: comments,
                    });
                }
                let setting = self.ident("a setting, or `}`")?;
                self.expect_tok(Tok::Eq, "`=`")?;
                settings.push(SettingLine {
                    comments,
                    name: setting,
                    value: self.expr()?,
                });
            }
        } else if self.eat_word("dependency") {
            self.dependency()
        } else if self.eat_word("state") {
            let name = self.ident("a state name")?;
            self.expect_tok(Tok::Eq, "`=`")?;
            let init = self.expr()?;
            Ok(ItemKind::State { name, init })
        } else if self.eat_word("random") {
            let name = self.ident("a name")?;
            self.expect_tok(Tok::Eq, "`=`")?;
            let sources = self.alternatives()?;
            Ok(ItemKind::Random { name, sources })
        } else if self.eat_word("action") {
            let name = self.ident("an action name")?;
            self.expect_tok(Tok::LParen, "`(`")?;
            let mut params = Vec::new();
            if self.peek().tok != Tok::RParen {
                loop {
                    let name = self.ident("an argument name")?;
                    self.expect_word("from")?;
                    let from = self.alternatives()?;
                    params.push(Param { name, from });
                    if self.peek().tok != Tok::Comma {
                        break;
                    }
                    self.next();
                }
            }
            self.expect_tok(Tok::RParen, "`,` or `)`")?;
            let body = self.block()?;
            Ok(ItemKind::Action { name, params, body })
        } else if self.eat_word("expect") {
            if self.effect_follows() {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "an effect is expected of a request, inside an action; outside the actions, an `expect` line is about every response",
                ));
            }
            Ok(ItemKind::Expect(self.expect_fields()?))
        } else if self.eat_word("invariant") {
            let name = self.ident("an invariant name")?;
            self.expect_tok(Tok::LBrace, "`{`")?;
            let mut conditions = Vec::new();
            loop {
                let comments = self.comments();
                if self.peek().tok == Tok::RBrace {
                    self.next();
                    return Ok(ItemKind::Invariant {
                        name,
                        conditions,
                        trailing: comments,
                    });
                }
                if let Some(d) = self.not_in_invariant(&name) {
                    return Err(d);
                }
                conditions.push(Condition {
                    comments,
                    expr: self.expr()?,
                });
            }
        } else {
            Err(self.unexpected(
                "`service`, `protocol`, `dependency`, `state`, `random`, `action`, `invariant` or `expect`",
            ))
        }
    }

    /// An action's line in an invariant, which only holds conditions on the model (ADR 0019).
    fn not_in_invariant(&self, name: &Ident) -> Option<Diagnostic> {
        let span = self.peek().span.clone();
        if self.is_word("do") || self.is_word("request") {
            Some(Diagnostic::new(
                span,
                format!(
                    "an invariant is checked after every action without disturbing the service, so it cannot send a request; to check the service, write an action: `action {}() {{ … }}`",
                    name.name
                ),
            ))
        } else if ["expect", "when", "otherwise", "afterwards"]
            .iter()
            .any(|w| self.is_word(w))
        {
            Some(Diagnostic::new(
                span,
                "an invariant holds conditions on the model, one per line, such as `count(store) >= 0`",
            ))
        } else {
            None
        }
    }

    /// A `dependency` block, after its keyword (ADR 0038).
    fn dependency(&mut self) -> Result<ItemKind> {
        let name = self.ident("a dependency name")?;
        self.expect_tok(Tok::LBrace, "`{`")?;
        let comments = self.comments();
        if !comments.is_empty() {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a dependency's first line is `imitate <imitation> on \"<host>:<port>\"`; put comments about it above the block",
            ));
        }
        self.expect_word("imitate")?;
        let imitation = self.ident("an imitation, such as `sqs`")?;
        self.expect_word("on")?;
        let at = self.expr()?;
        let mut entries = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(ItemKind::Dependency(Dependency {
                    name,
                    imitation,
                    at,
                    entries,
                    trailing: comments,
                }));
            }
            let word = self.ident("a setting, a resource, or `}`")?;
            if self.peek().tok == Tok::Eq {
                self.next();
                entries.push(DependencyEntry::Setting(SettingLine {
                    comments,
                    name: word,
                    value: self.expr()?,
                }));
                continue;
            }
            let resource = self.ident("a resource name after its kind, or `=` after a setting")?;
            self.expect_tok(Tok::LBrace, "`{`")?;
            let mut settings = Vec::new();
            let trailing = loop {
                let comments = self.comments();
                if self.peek().tok == Tok::RBrace {
                    self.next();
                    break comments;
                }
                let setting = self.ident("a setting, or `}`")?;
                self.expect_tok(Tok::Eq, "`=`")?;
                settings.push(SettingLine {
                    comments,
                    name: setting,
                    value: self.expr()?,
                });
            };
            entries.push(DependencyEntry::Resource(ResourceBlock {
                comments,
                kind: word,
                name: resource,
                settings,
                trailing,
            }));
        }
    }

    fn service_entry(&mut self) -> Result<EntryKind> {
        let word = match &self.peek().tok {
            Tok::Ident(w) => w.clone(),
            _ => String::new(),
        };
        let value = |p: &mut Self| -> Result<Expr> {
            p.expect_tok(Tok::Eq, "`=`")?;
            p.expr()
        };
        let kind = match word.as_str() {
            "image" => {
                self.next();
                EntryKind::Image(value(self)?)
            }
            "layer" => {
                self.next();
                let dir = self.expr()?;
                self.expect_word("at")?;
                EntryKind::Layer {
                    dir,
                    at: self.expr()?,
                }
            }
            "workdir" => {
                self.next();
                EntryKind::Workdir(value(self)?)
            }
            "command" => {
                self.next();
                EntryKind::Command(value(self)?)
            }
            "env" => {
                self.next();
                let name = self.ident("an environment variable name")?;
                EntryKind::Env {
                    name,
                    value: value(self)?,
                }
            }
            "port" => {
                self.next();
                let name = self.ident("a port name")?;
                EntryKind::Port {
                    name,
                    number: value(self)?,
                }
            }
            "ready_timeout" => {
                self.next();
                EntryKind::ReadyTimeout(value(self)?)
            }
            "memory_limit" => {
                self.next();
                EntryKind::MemoryLimit(value(self)?)
            }
            _ => {
                return Err(self.unexpected(
                    "`image`, `layer`, `workdir`, `command`, `env`, `port`, `ready_timeout`, `memory_limit` or `}`",
                ));
            }
        };
        Ok(kind)
    }

    /// Generators separated by `or`.
    fn alternatives(&mut self) -> Result<Vec<Source>> {
        let mut sources = vec![self.source()?];
        while self.eat_word("or") {
            sources.push(self.source()?);
        }
        Ok(sources)
    }

    fn source(&mut self) -> Result<Source> {
        let start = self.peek().span.start;
        let kind = if self.eat_word("earlier") {
            SourceKind::Earlier(self.ident("the name of a `random` definition")?)
        } else if self.eat_word("text") {
            if self.eat_word("matching") {
                match &self.peek().tok {
                    Tok::Regex(re) => {
                        let re = re.clone();
                        let span = self.next().span;
                        SourceKind::Matching(re, span.start + 1..span.end - 1)
                    }
                    _ => return Err(self.unexpected("a regular expression `/…/`")),
                }
            } else if self.is_word("with") {
                let (lo, hi) = self.length(start)?;
                SourceKind::TextLength(lo, hi)
            } else {
                SourceKind::Text
            }
        } else if self.eat_word("integer") {
            self.expect_word("between")?;
            let lo = self.signed_integer()?;
            self.expect_word("and")?;
            let hi = self.signed_integer()?;
            if lo > hi {
                return Err(Diagnostic::new(
                    start..self.prev_end(),
                    format!("the range is empty: {lo} is greater than {hi}"),
                ));
            }
            SourceKind::Integer(lo, hi)
        } else if self.eat_word("duration") {
            self.expect_word("between")?;
            let lo = self.signed_duration()?;
            self.expect_word("and")?;
            let hi = self.signed_duration()?;
            let millis = |(n, unit): (i64, DurationUnit)| i128::from(n) * unit.millis() as i128;
            if millis(lo) > millis(hi) {
                return Err(Diagnostic::new(
                    start..self.prev_end(),
                    format!(
                        "the range is empty: {}{} is longer than {}{}",
                        lo.0,
                        lo.1.as_str(),
                        hi.0,
                        hi.1.as_str()
                    ),
                ));
            }
            SourceKind::Duration(lo, hi)
        } else if self.is_word("one") && *self.peek_at(1) == Tok::Ident("of".into()) {
            self.next();
            self.next();
            SourceKind::OneOf(self.ident("the name of a state")?)
        } else if self.is_word("list") && *self.peek_at(1) == Tok::Ident("of".into()) {
            self.next();
            self.next();
            let element = Box::new(self.source()?);
            let unique = if self.eat_word("unique") {
                if self.eat_word("by") {
                    Some(Unique::By(self.field_name()?.0))
                } else {
                    Some(Unique::Whole)
                }
            } else {
                None
            };
            if !self.is_word("with") {
                return Err(self.unexpected(
                    "`with length between …`, as in `list of items with length between 1 and 10`",
                ));
            }
            let (lo, hi) = self.length(start)?;
            SourceKind::List {
                element,
                unique,
                lo,
                hi,
            }
        } else if self.eat_word("absent") {
            SourceKind::Absent
        } else if self.eat_word("invalid") {
            SourceKind::Invalid(self.ident("the name of a `random` definition")?)
        } else if self.peek().tok == Tok::LBrace {
            self.object_source()?
        } else if let Some(literal) = self.literal_source()? {
            SourceKind::Literal(literal)
        } else if matches!(&self.peek().tok, Tok::Ident(w) if !KEYWORDS.contains(&w.as_str())) {
            SourceKind::Ref(self.ident("a `random` definition")?)
        } else {
            return Err(self.unexpected(
                "a generator, such as `text`, `integer between 1 and 10`, `one of <state>`, a literal or the name of a `random` definition",
            ));
        };
        Ok(Source {
            kind,
            span: start..self.prev_end(),
        })
    }

    /// `with length between <lo> and <hi>`, for text and lists.
    fn length(&mut self, start: usize) -> Result<(i64, i64)> {
        self.expect_word("with")?;
        self.expect_word("length")?;
        self.expect_word("between")?;
        let lo = self.signed_integer()?;
        self.expect_word("and")?;
        let hi = self.signed_integer()?;
        if lo < 0 {
            return Err(Diagnostic::new(
                start..self.prev_end(),
                "a length cannot be negative",
            ));
        }
        if lo > hi {
            return Err(Diagnostic::new(
                start..self.prev_end(),
                format!("the range is empty: {lo} is greater than {hi}"),
            ));
        }
        Ok((lo, hi))
    }

    /// A literal that draws itself, if one is next.
    fn literal_source(&mut self) -> Result<Option<Expr>> {
        let t = self.peek().clone();
        let literal = match &t.tok {
            Tok::Str(parts) if parts.iter().all(|p| matches!(p, StrTok::Lit(_))) => true,
            Tok::Str(_) => {
                return Err(Diagnostic::new(
                    t.span,
                    "a generator's text is a literal, without `{…}`",
                ));
            }
            Tok::Num(_) | Tok::Minus | Tok::Raw { .. } => true,
            Tok::Ident(w) => matches!(w.as_str(), "true" | "false" | "null"),
            _ => false,
        };
        if !literal {
            return Ok(None);
        }
        Ok(Some(self.unary()?))
    }

    /// A field name in quotes, and where it is.
    fn field_name(&mut self) -> Result<(String, Span)> {
        let key_tok = self.peek().clone();
        let key = match &key_tok.tok {
            Tok::Str(parts) => match parts.as_slice() {
                [] => String::new(),
                [StrTok::Lit(s)] => s.clone(),
                _ => {
                    return Err(Diagnostic::new(
                        key_tok.span.clone(),
                        "a field name cannot use `{…}`",
                    ));
                }
            },
            _ => return Err(self.unexpected("a field name in quotes, such as \"id\"")),
        };
        self.next();
        Ok((key, key_tok.span))
    }

    /// `{...<random>, "<field>": <generator> or …, …}`
    fn object_source(&mut self) -> Result<SourceKind> {
        self.expect_tok(Tok::LBrace, "`{`")?;
        let mut spread = None;
        let mut fields = Vec::new();
        if self.peek().tok == Tok::Ellipsis {
            self.next();
            spread = Some(self.ident("the name of a `random` definition after `...`")?);
            if self.peek().tok == Tok::Comma {
                self.next();
            }
        }
        while self.peek().tok != Tok::RBrace {
            let (key, key_span) = self.field_name()?;
            self.expect_tok(Tok::Colon, "`:`")?;
            let alts = self.alternatives()?;
            fields.push(GenField {
                key,
                key_span,
                alts,
            });
            if self.peek().tok != Tok::Comma {
                break;
            }
            self.next();
        }
        self.expect_tok(Tok::RBrace, "`,` or `}`")?;
        Ok(SourceKind::Object { spread, fields })
    }

    /// An integer literal, possibly negative.
    fn signed_integer(&mut self) -> Result<i64> {
        let negative = self.peek().tok == Tok::Minus;
        if negative {
            self.next();
        }
        match self.peek().tok {
            Tok::Num(n) => {
                self.next();
                Ok(if negative { -n } else { n })
            }
            _ => Err(self.unexpected("an integer")),
        }
    }

    /// A duration literal, possibly negative, such as `10s`.
    fn signed_duration(&mut self) -> Result<(i64, DurationUnit)> {
        let negative = self.peek().tok == Tok::Minus;
        if negative {
            self.next();
        }
        match self.peek().tok {
            Tok::Duration(n, unit) => {
                let span = self.next().span;
                let n = i64::try_from(n)
                    .map_err(|_| Diagnostic::new(span, "this duration is too long"))?;
                Ok((if negative { -n } else { n }, unit))
            }
            _ => Err(self.unexpected("a duration, such as `10s`")),
        }
    }

    fn block(&mut self) -> Result<Block> {
        self.expect_tok(Tok::LBrace, "`{`")?;
        let mut stmts = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(Block {
                    stmts,
                    trailing: comments,
                });
            }
            let start = self.peek().span.start;
            let kind = self.stmt()?;
            stmts.push(Stmt {
                comments,
                kind,
                span: start..self.prev_end(),
            });
        }
    }

    fn stmt(&mut self) -> Result<StmtKind> {
        if self.is_word("request") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "an action's request starts with `do`, as in `do http GET \"/\" on api` (ADR 0039)",
            ));
        }
        if self.eat_word("do") {
            self.stimulus()
        } else if self.eat_word("expect") {
            if self.effect_follows() {
                Ok(StmtKind::Effect(self.effect()?))
            } else {
                Ok(StmtKind::Expect(self.expect_fields()?))
            }
        } else if self.eat_word("when") {
            let cond = self.expr()?;
            self.expect_tok(Tok::Arrow, "`->`")?;
            Ok(StmtKind::When(cond, self.outcome()?))
        } else if self.eat_word("otherwise") {
            self.expect_tok(Tok::Arrow, "`->`")?;
            Ok(StmtKind::Otherwise(self.outcome()?))
        } else if self.eat_word("afterwards") {
            let e = self.expr()?;
            if self.eat_word("becomes") {
                let value = self.line_value()?;
                if self.is_word("for") {
                    self.next();
                    self.expect_word("each")?;
                    let name = self.ident("a name for each element")?;
                    self.expect_word("in")?;
                    let collection = self.postfix()?;
                    let filter = if self.eat_word("where") {
                        Some(self.line_value()?)
                    } else {
                        None
                    };
                    return Ok(StmtKind::Afterwards(Post::BecomesEach(
                        e,
                        value,
                        Box::new(Each {
                            name,
                            collection,
                            filter,
                        }),
                    )));
                }
                Ok(StmtKind::Afterwards(Post::Becomes(e, value)))
            } else {
                Ok(StmtKind::Afterwards(Post::Fact(e)))
            }
        } else {
            Err(self.unexpected("`do`, `expect`, `when`, `otherwise`, `afterwards` or `}`"))
        }
    }

    /// What follows `do`: the one thing pbt does in an action (ADR 0039).
    fn stimulus(&mut self) -> Result<StmtKind> {
        // `close` and `clock` follow `do` only here, so they stay usable as names (ADR 0034).
        if self.eat_word("close") {
            return Ok(StmtKind::Close(self.line_value()?));
        }
        if self.eat_word("clock") {
            self.expect_word("advance")?;
            return Ok(StmtKind::Advance(self.line_value()?));
        }
        if let Tok::Ident(w) = &self.peek().tok
            && self.dependencies.contains(w)
        {
            return Ok(StmtKind::Operation(self.operation(false)?));
        }
        let protocol = self.ident("a protocol, a dependency, `close` or `clock`")?;
        let Some(adapter) = protocol::adapter(&protocol.name) else {
            return Err(Diagnostic::new(
                protocol.span.clone(),
                format!(
                    "unknown protocol `{}`; the protocols are {}",
                    protocol.name,
                    protocol::known()
                ),
            ));
        };
        let head = self.head(adapter.declaration())?;
        self.expect_word("on")?;
        let port = self.ident("a port name")?;
        let with = self.with_fields()?;
        Ok(StmtKind::Request(Request {
            protocol,
            head,
            port,
            with,
        }))
    }

    /// `<dependency> <name> <head> [on <resource>] [with <field> <value>, …]` (ADR 0038). In an effect line,
    /// the fields' values leave a `for each` after them to the line.
    fn operation(&mut self, effect: bool) -> Result<Operation> {
        let dependency = self.ident("a dependency")?;
        let name = self.ident("one of the dependency's operations")?;
        let mut head = Vec::new();
        let ends = |p: &Self| {
            matches!(p.peek().tok, Tok::Comma | Tok::RBrace | Tok::Eof)
                || [
                    "on",
                    "with",
                    "expect",
                    "when",
                    "otherwise",
                    "afterwards",
                    "for",
                    "where",
                    "do",
                ]
                .iter()
                .any(|w| p.is_word(w))
        };
        while !ends(self) {
            head.push(self.line_value()?);
        }
        let resource = if self.eat_word("on") {
            Some(self.ident("a resource of the dependency")?)
        } else {
            None
        };
        let with = self.with_fields_of_line(effect)?;
        Ok(Operation {
            dependency,
            name,
            head,
            resource,
            with,
        })
    }

    /// What follows a rule's `->`.
    fn outcome(&mut self) -> Result<Outcome> {
        if self.peek().tok == Tok::LBrace {
            Ok(Outcome::Block(self.block()?))
        } else {
            if !self.is_word("expect") {
                return Err(self.unexpected("`expect` or `{`"));
            }
            self.next();
            if self.effect_follows() {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "a rule written on one line expects only the response; put effects in a block, after its `expect` line",
                ));
            }
            Ok(Outcome::Line(self.expect_fields()?))
        }
    }

    /// Whether the `expect` just read is about an effect rather than the response (ADR 0021).
    fn effect_follows(&self) -> bool {
        ["file", "connection", "http"]
            .iter()
            .any(|w| self.is_word(w))
            || self.dependencies.iter().any(|d| self.is_word(d))
            || (["event", "end"].iter().any(|w| self.is_word(w))
                && *self.peek_at(1) == Tok::Ident("on".into()))
    }

    /// A value in a line that may end with `for each`: an expression without a `for each` of its own, so that
    /// one after it belongs to the line (ADR 0034).
    fn line_value(&mut self) -> Result<Expr> {
        self.binary(BinOp::Or.precedence())
    }

    /// `, <field> <pattern>` after an event or an end, up to `, within`.
    fn event_fields(&mut self) -> Result<Vec<(Ident, Expr)>> {
        let mut out = Vec::new();
        while self.peek().tok == Tok::Comma && *self.peek_at(1) != Tok::Ident("within".into()) {
            self.next();
            let name = self.ident("a field of the event")?;
            out.push((name, self.line_value()?));
        }
        Ok(out)
    }

    /// An effect line, after `expect`.
    fn effect(&mut self) -> Result<Effect> {
        let kind = if let Tok::Ident(w) = &self.peek().tok
            && self.dependencies.contains(w)
        {
            EffectKind::Dependency(Box::new(self.operation(true)?))
        } else if self.eat_word("file") {
            let word = self.ident("`created`, `changed` or `deleted`")?;
            let change = match word.name.as_str() {
                "created" => pbt_runner::FileChange::Created,
                "changed" => pbt_runner::FileChange::Changed,
                "deleted" => pbt_runner::FileChange::Deleted,
                _ => {
                    return Err(Diagnostic::new(
                        word.span,
                        "a file is `created`, `changed` or `deleted`",
                    ));
                }
            };
            self.expect_word("at")?;
            let path = self.line_value()?;
            let contents = self.contents()?;
            if let (pbt_runner::FileChange::Deleted, Some(c)) = (change, &contents) {
                return Err(Diagnostic::new(
                    c.span.clone(),
                    "a deleted file has no contents",
                ));
            }
            EffectKind::File {
                change,
                path,
                contents,
            }
        } else if self.eat_word("connection") {
            self.expect_word("on")?;
            let destination = self.line_value()?;
            EffectKind::Connection {
                destination,
                contents: self.contents()?,
            }
        } else if self.eat_word("event") {
            self.expect_word("on")?;
            let handle = self.line_value()?;
            EffectKind::Event {
                handle,
                fields: self.event_fields()?,
            }
        } else if self.eat_word("end") {
            self.expect_word("on")?;
            let handle = self.line_value()?;
            EffectKind::End {
                handle,
                fields: self.event_fields()?,
            }
        } else {
            self.expect_word("http")?;
            let http = protocol::adapter("http").expect("http is built in");
            let mut head = self.head(http.declaration())?.into_iter();
            let (Some(HeadArg::Word(method)), Some(HeadArg::Expr(path))) =
                (head.next(), head.next())
            else {
                unreachable!("http's head is a method and a path")
            };
            self.expect_word("on")?;
            let destination = self.line_value()?;
            let mut body = None;
            for (field, value) in self.with_fields_of_line(true)? {
                if field.name != "body" {
                    return Err(Diagnostic::new(
                        field.span,
                        format!(
                            "`{}` cannot be checked on a request the service sends yet; only `body` can",
                            field.name
                        ),
                    ));
                }
                body = Some(value);
            }
            EffectKind::Http {
                method,
                path,
                destination,
                body,
            }
        };
        let within = if self.peek().tok == Tok::Comma {
            self.next();
            if !self.is_word("within") {
                return Err(self.unexpected("`within`"));
            }
            Some(self.within()?)
        } else {
            None
        };
        let where_ = if self.eat_word("where") {
            Some(self.line_value()?)
        } else {
            None
        };
        let each = if self.is_word("for") {
            self.next();
            self.expect_word("each")?;
            let name = self.ident("a name for each element")?;
            self.expect_word("in")?;
            let collection = self.postfix()?;
            let filter = if self.eat_word("where") {
                Some(self.line_value()?)
            } else {
                None
            };
            Some(Box::new(Each {
                name,
                collection,
                filter,
            }))
        } else {
            None
        };
        Ok(Effect {
            kind,
            within,
            where_,
            each,
        })
    }

    /// A request's head, as its protocol declares it (ADR 0032): fixed words, words of a fixed set, and values.
    fn head(&mut self, decl: &Declaration) -> Result<Vec<HeadArg>> {
        let mut out = Vec::new();
        for part in &decl.head {
            match part {
                HeadPart::Word(w) => {
                    self.expect_word(w)?;
                }
                HeadPart::Choice { name, words } => {
                    let word = match &self.peek().tok {
                        Tok::Ident(w) if words.contains(w) => w.clone(),
                        _ => {
                            return Err(self.unexpected(&format!(
                                "the {} {} ({})",
                                decl.name.to_uppercase(),
                                name.to_lowercase(),
                                words.join(", ")
                            )));
                        }
                    };
                    let span = self.next().span;
                    out.push(HeadArg::Word(Ident { name: word, span }));
                }
                HeadPart::Slot { .. } => out.push(HeadArg::Expr(self.expr()?)),
            }
        }
        Ok(out)
    }

    /// `with <field> <value>, …` after a request's destination, if it is there. A `,` before `within` ends it.
    fn with_fields(&mut self) -> Result<Vec<(Ident, Expr)>> {
        self.with_fields_of_line(false)
    }

    /// `with <field> <value>, …`, in an effect line when `effect`, whose values leave a `for each` after them
    /// to the line.
    fn with_fields_of_line(&mut self, effect: bool) -> Result<Vec<(Ident, Expr)>> {
        let mut out = Vec::new();
        if !self.eat_word("with") {
            return Ok(out);
        }
        loop {
            let name = self.ident("a request field")?;
            let value = if effect {
                self.line_value()?
            } else {
                self.expr()?
            };
            out.push((name, value));
            if self.peek().tok != Tok::Comma || *self.peek_at(1) == Tok::Ident("within".into()) {
                return Ok(out);
            }
            self.next();
        }
    }

    /// `, contents <value>` after a file or a connection, if it is there.
    fn contents(&mut self) -> Result<Option<Expr>> {
        if self.peek().tok != Tok::Comma || *self.peek_at(1) != Tok::Ident("contents".into()) {
            return Ok(None);
        }
        self.next();
        self.next();
        Ok(Some(self.line_value()?))
    }

    /// `within <duration>`, the last field of an `expect` line (ADR 0030).
    fn within(&mut self) -> Result<Expr> {
        self.expect_word("within")?;
        let e = self.line_value()?;
        if self.peek().tok == Tok::Comma {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "`within` is the last field of an `expect` line",
            ));
        }
        Ok(e)
    }

    fn expect_fields(&mut self) -> Result<Expect> {
        let mut fields = Vec::new();
        let mut within = None;
        loop {
            if self.is_word("within") {
                within = Some(self.within()?);
                break;
            }
            let name = self.ident("a response field")?;
            let value = self.expr()?;
            fields.push((name, value));
            if self.peek().tok != Tok::Comma {
                break;
            }
            self.next();
        }
        let where_ = if self.eat_word("where") {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Expect {
            fields,
            within,
            where_,
        })
    }

    /// An expression, with `for each` binding most loosely (ADR 0019).
    pub(crate) fn expr(&mut self) -> Result<Expr> {
        let mut e = self.binary(BinOp::Or.precedence())?;
        while self.is_word("for") {
            let binder = self.binder(e)?;
            let span = binder.body.span.start..self.prev_end();
            e = Expr {
                kind: ExprKind::ForEach(Box::new(binder)),
                span,
            };
        }
        Ok(e)
    }

    /// `for each <name> in <collection>` after `body`. The collection is a name, possibly indexed, so that
    /// an operator after it belongs to the expression around.
    fn binder(&mut self, body: Expr) -> Result<Binder> {
        self.expect_word("for")?;
        self.expect_word("each")?;
        let name = self.ident("a name for each element")?;
        self.expect_word("in")?;
        let collection = self.postfix()?;
        let filter = if self.eat_word("where") {
            Some(self.line_value()?)
        } else {
            None
        };
        Ok(Binder {
            body,
            name,
            collection,
            filter,
        })
    }

    fn binary(&mut self, min: u8) -> Result<Expr> {
        let mut left = self.unary()?;
        loop {
            let op = match &self.peek().tok {
                Tok::Ident(w) if w == "or" => BinOp::Or,
                Tok::Ident(w) if w == "and" => BinOp::And,
                Tok::Ident(w) if w == "in" => BinOp::In,
                Tok::Ident(w) if w == "not" && *self.peek_at(1) == Tok::Ident("in".into()) => {
                    BinOp::NotIn
                }
                Tok::Eq => BinOp::Eq,
                Tok::Ne => BinOp::Ne,
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                Tok::Star => BinOp::Mul,
                _ => return Ok(left),
            };
            let prec = op.precedence();
            if prec < min {
                return Ok(left);
            }
            self.next();
            if op == BinOp::NotIn {
                self.next();
            }
            let right = if prec == 4 {
                // Comparisons do not chain.
                let right = self.binary(prec + 1)?;
                if let Tok::Eq | Tok::Ne | Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge = self.peek().tok {
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        "comparisons cannot be chained; use `and`",
                    ));
                }
                right
            } else {
                self.binary(prec + 1)?
            };
            let span = left.span.start..right.span.end;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                span,
            };
        }
    }

    fn unary(&mut self) -> Result<Expr> {
        if self.peek().tok == Tok::Minus {
            let start = self.next().span.start;
            let inner = self.postfix()?;
            let span = start..inner.span.end;
            let kind = match inner.kind {
                ExprKind::Num(n) => ExprKind::Num(-n),
                _ => ExprKind::Neg(Box::new(inner)),
            };
            return Ok(Expr { kind, span });
        }
        if self.is_word("not") && *self.peek_at(1) != Tok::Ident("in".into()) {
            let start = self.next().span.start;
            let inner = self.binary(3)?;
            let span = start..inner.span.end;
            return Ok(Expr {
                kind: ExprKind::Not(Box::new(inner)),
                span,
            });
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr> {
        let mut e = self.primary()?;
        if self.peek().tok == Tok::Dot {
            let ExprKind::Name(dependency) = &e.kind else {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "`.` follows a dependency's name, as in `sqs.shipments`",
                ));
            };
            let dependency = Ident {
                name: dependency.clone(),
                span: e.span.clone(),
            };
            self.next();
            let resource = self.ident("a resource of the dependency")?;
            let span = e.span.start..resource.span.end;
            e = Expr {
                kind: ExprKind::Read(dependency, Box::new(resource)),
                span,
            };
        }
        while self.peek().tok == Tok::LBracket {
            self.next();
            let index = self.expr()?;
            let end = self.expect_tok(Tok::RBracket, "`]`")?.end;
            let span = e.span.start..end;
            e = Expr {
                kind: ExprKind::Index(Box::new(e), Box::new(index)),
                span,
            };
        }
        // `as` binds more tightly than any operator (ADR 0020).
        if self.is_word("as") {
            self.next();
            let form = if self.eat_word("seconds") {
                Form::Seconds
            } else if self.eat_word("unix") {
                self.expect_word("seconds")?;
                Form::UnixSeconds
            } else {
                return Err(self.unexpected("`seconds` or `unix seconds` after `as`"));
            };
            let span = e.span.start..self.prev_end();
            e = Expr {
                kind: ExprKind::As(Box::new(e), form),
                span,
            };
        }
        Ok(e)
    }

    fn primary(&mut self) -> Result<Expr> {
        let t = self.peek().clone();
        let kind = match &t.tok {
            Tok::Num(n) => {
                self.next();
                ExprKind::Num(*n)
            }
            Tok::Str(parts) => {
                self.next();
                let mut out = Vec::new();
                for part in parts {
                    out.push(match part {
                        StrTok::Lit(s) => StrPart::Lit(s.clone()),
                        StrTok::Interp(span) => StrPart::Interp(self.interpolation(span.clone())?),
                    });
                }
                ExprKind::Str(out)
            }
            Tok::Raw { text, lines } => {
                self.next();
                ExprKind::Raw {
                    text: text.clone(),
                    lines: lines.clone(),
                }
            }
            Tok::LParen => {
                self.next();
                let inner = self.expr()?;
                let end = self.expect_tok(Tok::RParen, "`)`")?.end;
                return Ok(Expr {
                    kind: inner.kind,
                    span: t.span.start..end,
                });
            }
            Tok::Duration(n, unit) => {
                self.next();
                ExprKind::Duration(*n, *unit)
            }
            Tok::Size(n, unit) => {
                self.next();
                ExprKind::Size(*n, *unit)
            }
            Tok::LBracket => {
                self.next();
                let mut items = Vec::new();
                let mut rest = false;
                while self.peek().tok != Tok::RBracket {
                    // A bare `...` last allows more elements (ADR 0033).
                    if self.peek().tok == Tok::Ellipsis {
                        self.next();
                        rest = true;
                        if self.peek().tok == Tok::Comma {
                            self.next();
                        }
                        if self.peek().tok != Tok::RBracket {
                            return Err(self.unexpected("`]` after `...`, which comes last"));
                        }
                        break;
                    }
                    items.push(self.expr()?);
                    if self.peek().tok != Tok::Comma {
                        break;
                    }
                    self.next();
                }
                self.expect_tok(Tok::RBracket, "`,` or `]`")?;
                // One element with `for each` is the list of its values (ADR 0028).
                if !rest && items.len() == 1 && matches!(items[0].kind, ExprKind::ForEach(_)) {
                    let Some(Expr {
                        kind: ExprKind::ForEach(b),
                        ..
                    }) = items.pop()
                    else {
                        unreachable!("checked above")
                    };
                    ExprKind::Each(b)
                } else {
                    ExprKind::List { items, rest }
                }
            }
            Tok::Ident(w) if w == "empty" => {
                self.next();
                if self.eat_word("set") {
                    ExprKind::EmptySet
                } else {
                    self.expect_word("map")?;
                    ExprKind::EmptyMap
                }
            }
            Tok::Ident(w) if w == "true" || w == "false" => {
                let b = w == "true";
                self.next();
                ExprKind::Bool(b)
            }
            Tok::Ident(w) if w == "null" => {
                self.next();
                ExprKind::Null
            }
            Tok::Ident(w) if w == NOW => {
                self.next();
                ExprKind::Name(NOW.into())
            }
            Tok::Ident(w) if w == "any" => {
                self.next();
                ExprKind::Any(self.ident("a name for the value")?)
            }
            Tok::LBrace => {
                self.next();
                let mut fields = Vec::new();
                let mut rest = false;
                let mut spread = None;
                // `...<value>` first copies an object's fields; a bare `...` last allows others (ADR 0028).
                if self.peek().tok == Tok::Ellipsis
                    && !matches!(self.peek_at(1), Tok::RBrace | Tok::Comma)
                {
                    self.next();
                    spread = Some(Box::new(self.postfix()?));
                    if self.peek().tok == Tok::Comma {
                        self.next();
                    }
                }
                while self.peek().tok != Tok::RBrace {
                    if self.peek().tok == Tok::Ellipsis {
                        self.next();
                        rest = true;
                        if self.peek().tok == Tok::Comma {
                            self.next();
                        }
                        if self.peek().tok != Tok::RBrace {
                            return Err(self.unexpected("`}` after `...`, which comes last"));
                        }
                        break;
                    }
                    let (key, key_span) = self.field_name()?;
                    self.expect_tok(Tok::Colon, "`:`")?;
                    let value = self.expr()?;
                    fields.push(Field {
                        key,
                        key_span,
                        value,
                    });
                    if self.peek().tok != Tok::Comma {
                        break;
                    }
                    self.next();
                }
                self.expect_tok(Tok::RBrace, "`,` or `}`")?;
                ExprKind::Object {
                    spread,
                    fields,
                    rest,
                }
            }
            Tok::Ident(w) if w == "sum" => {
                self.next();
                self.expect_word("of")?;
                let body = self.binary(BinOp::Or.precedence())?;
                if !self.is_word("for") {
                    return Err(self.unexpected("`for each`, as in `sum of x[k] for each k in x`"));
                }
                ExprKind::Sum(Box::new(self.binder(body)?))
            }
            Tok::Ident(w) if w == "count" => {
                self.next();
                self.expect_tok(Tok::LParen, "`(`")?;
                let inner = self.expr()?;
                self.expect_tok(Tok::RParen, "`)`")?;
                ExprKind::Count(Box::new(inner))
            }
            Tok::Ident(_) => ExprKind::Name(self.ident("a value")?.name),
            _ => return Err(self.unexpected("a value")),
        };
        Ok(Expr {
            kind,
            span: t.span.start..self.prev_end(),
        })
    }

    /// Parses the expression inside a string's `{…}`, which starts at byte `span.start` of the source.
    fn interpolation(&self, span: Span) -> Result<Expr> {
        let inner = &self.src[span.clone()];
        let shift = |mut d: Diagnostic| {
            d.span = d.span.start + span.start..d.span.end + span.start;
            d
        };
        let mut tokens = lex(inner).map_err(shift)?;
        for t in &mut tokens {
            t.span = t.span.start + span.start..t.span.end + span.start;
        }
        let mut p = Parser::new(self.src, tokens);
        p.dependencies = self.dependencies.clone();
        if p.peek().tok == Tok::Eof {
            return Err(Diagnostic::new(
                span.start.saturating_sub(1)..span.end + 1,
                "`{}` needs a value inside; write `\\{` for a literal brace",
            ));
        }
        let e = p.expr()?;
        if p.peek().tok != Tok::Eof {
            return Err(p.unexpected("`}`"));
        }
        Ok(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence() {
        let file = parse("state x = a = b and not c in d or e").unwrap();
        let ItemKind::State { init, .. } = &file.items[0].kind else {
            panic!()
        };
        let ExprKind::Binary(BinOp::Or, left, _) = &init.kind else {
            panic!("{init:?}")
        };
        let ExprKind::Binary(BinOp::And, eq, not) = &left.kind else {
            panic!()
        };
        assert!(matches!(eq.kind, ExprKind::Binary(BinOp::Eq, _, _)));
        let ExprKind::Not(inner) = &not.kind else {
            panic!()
        };
        assert!(matches!(inner.kind, ExprKind::Binary(BinOp::In, _, _)));
    }

    #[test]
    fn not_in() {
        let file = parse("action a() { afterwards key not in store }").unwrap();
        let ItemKind::Action { body, .. } = &file.items[0].kind else {
            panic!()
        };
        let StmtKind::Afterwards(Post::Fact(e)) = &body.stmts[0].kind else {
            panic!()
        };
        assert!(matches!(e.kind, ExprKind::Binary(BinOp::NotIn, _, _)));
    }

    #[test]
    fn interpolation_spans_point_into_the_file() {
        let src = "state x = \"a{count(y)}\"";
        let file = parse(src).unwrap();
        let ItemKind::State { init, .. } = &file.items[0].kind else {
            panic!()
        };
        let ExprKind::Str(parts) = &init.kind else {
            panic!()
        };
        let StrPart::Interp(e) = &parts[1] else {
            panic!()
        };
        assert_eq!(&src[e.span.clone()], "count(y)");
    }

    #[test]
    fn arithmetic_binds_tighter_than_comparison() {
        let file = parse("state x = a > b - 1 and c <= -2").unwrap();
        let ItemKind::State { init, .. } = &file.items[0].kind else {
            panic!()
        };
        let ExprKind::Binary(BinOp::And, gt, le) = &init.kind else {
            panic!("{init:?}")
        };
        let ExprKind::Binary(BinOp::Gt, _, sub) = &gt.kind else {
            panic!("{gt:?}")
        };
        assert!(matches!(sub.kind, ExprKind::Binary(BinOp::Sub, _, _)));
        let ExprKind::Binary(BinOp::Le, _, n) = &le.kind else {
            panic!("{le:?}")
        };
        assert_eq!(n.kind, ExprKind::Num(-2));
        assert!(parse("state x = a < b < c").is_err());
    }

    #[test]
    fn rule_blocks_patterns_and_becomes() {
        let src = r#"action a(x from xs) {
  do http POST "/a" on api with body {"x": x}
  when x > 0 -> {
    expect status 201, body {"id": any id, ...} where id > 0
    afterwards s[id] becomes x
  }
  otherwise -> expect status 400
}"#;
        let file = parse(src).unwrap();
        let ItemKind::Action { body, .. } = &file.items[0].kind else {
            panic!()
        };
        let StmtKind::When(_, Outcome::Block(block)) = &body.stmts[1].kind else {
            panic!("{:?}", body.stmts[1])
        };
        let StmtKind::Expect(e) = &block.stmts[0].kind else {
            panic!()
        };
        assert!(e.where_.is_some());
        let ExprKind::Object { fields, rest, .. } = &e.fields[1].1.kind else {
            panic!()
        };
        assert!(*rest);
        assert!(matches!(fields[0].value.kind, ExprKind::Any(_)));
        assert!(matches!(
            block.stmts[1].kind,
            StmtKind::Afterwards(Post::Becomes(..))
        ));
        assert!(matches!(
            body.stmts[2].kind,
            StmtKind::Otherwise(Outcome::Line(_))
        ));
    }

    #[test]
    fn integer_and_one_of_sources() {
        let file = parse("random a = one of s or integer between -5 and 10").unwrap();
        let ItemKind::Random { sources, .. } = &file.items[0].kind else {
            panic!()
        };
        assert!(matches!(sources[0].kind, SourceKind::OneOf(_)));
        assert_eq!(sources[1].kind, SourceKind::Integer(-5, 10));
        assert!(parse("random a = integer between 3 and 1").is_err());
    }

    #[test]
    fn as_binds_more_tightly_than_arithmetic() {
        let file = parse("state x = now + ttl as unix seconds").unwrap();
        let ItemKind::State { init, .. } = &file.items[0].kind else {
            panic!()
        };
        let ExprKind::Binary(BinOp::Add, _, r) = &init.kind else {
            panic!("{init:?}")
        };
        assert!(matches!(r.kind, ExprKind::As(_, Form::UnixSeconds)));
        let file = parse("state x = (now + ttl) as unix seconds = 3").unwrap();
        let ItemKind::State { init, .. } = &file.items[0].kind else {
            panic!()
        };
        let ExprKind::Binary(BinOp::Eq, l, _) = &init.kind else {
            panic!("{init:?}")
        };
        assert!(matches!(l.kind, ExprKind::As(_, Form::UnixSeconds)));
        assert!(parse("state x = ttl as minutes").is_err());
    }

    #[test]
    fn duration_sources() {
        let file = parse("random d = duration between 1s and 24h").unwrap();
        let ItemKind::Random { sources, .. } = &file.items[0].kind else {
            panic!()
        };
        assert_eq!(
            sources[0].kind,
            SourceKind::Duration((1, DurationUnit::S), (24, DurationUnit::H))
        );
        assert!(parse("random d = duration between 2m and 60s").is_err());
    }

    #[test]
    fn within_is_the_last_field() {
        let src = r#"action a() {
  do http GET "/a" on api
  expect status 200, body "", within 10ms + 1ms * n where n > 0
  expect http POST "/e" on "h.test:80" with body "x", within 50ms
  expect file created at "/d/x", contents "x", within 100ms
  expect connection on "h.test:443", within 1s
}"#;
        let file = parse(src).unwrap();
        let ItemKind::Action { body, .. } = &file.items[0].kind else {
            panic!()
        };
        let StmtKind::Expect(e) = &body.stmts[1].kind else {
            panic!()
        };
        assert_eq!(e.fields.len(), 2);
        let Some(Expr {
            kind: ExprKind::Binary(BinOp::Add, _, mul),
            ..
        }) = &e.within
        else {
            panic!("{:?}", e.within)
        };
        assert!(matches!(mul.kind, ExprKind::Binary(BinOp::Mul, _, _)));
        assert!(e.where_.is_some());
        for stmt in &body.stmts[2..] {
            let StmtKind::Effect(e) = &stmt.kind else {
                panic!()
            };
            assert!(e.within.is_some(), "{stmt:?}");
        }
        assert!(parse("action a() { expect within 1s, status 200 }").is_err());
    }

    #[test]
    fn memory_limit_is_a_size() {
        let file = parse("service s { memory_limit = 40MiB }").unwrap();
        let ItemKind::Service { entries, .. } = &file.items[0].kind else {
            panic!()
        };
        assert_eq!(
            entries[0].kind,
            EntryKind::MemoryLimit(Expr {
                kind: ExprKind::Size(40, SizeUnit::MiB),
                span: 27..32
            })
        );
    }

    #[test]
    fn errors_say_what_was_expected() {
        let e = parse("action put(key keys) {}").unwrap_err();
        assert_eq!(e.message, "expected `from`, found `keys`");
        let e = parse("state state = 1").unwrap_err();
        assert_eq!(
            e.message,
            "`state` is a keyword and cannot be used as a state name"
        );
    }
}
