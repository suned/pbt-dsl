//! A recursive-descent parser for the version 1 grammar (ADR 0012). It stops at the first error.

use crate::diag::Diagnostic;
use crate::lexer::{StrTok, Tok, Token, lex};
use crate::protocol::{self, Declaration, HeadPart};
use crate::syntax::*;

pub fn parse(src: &str) -> std::result::Result<File, Diagnostic> {
    let tokens = lex(src)?;
    // A line that starts with an imitation's name is about a dependency it imitates (ADR 0038, 0040),
    // wherever it is declared.
    let after = |word: &str| -> Vec<String> {
        tokens
            .windows(2)
            .filter_map(|w| match (&w[0].tok, &w[1].tok) {
                (Tok::Ident(d), Tok::Ident(name)) if d == word => Some(name.clone()),
                _ => None,
            })
            .collect()
    };
    let imitations = after("imitate");
    let services = after("service");
    let dependencies = after("dependency");
    let mut p = Parser::new(src, tokens);
    p.imitations = imitations;
    p.services = services;
    p.dependencies = dependencies;
    p.file()
}

pub(crate) struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    /// The imitations the file's dependencies name.
    imitations: Vec<String>,
    /// The names of the file's services, for messages.
    services: Vec<String>,
    /// The names of the file's dependencies.
    dependencies: Vec<String>,
    /// The conditions after `any <name> where` read since the current `expect` line began (ADR 0042).
    conditions: Vec<Expr>,
    /// Whether `=` ends the expression being read, as after an `afterwards` line's target, so that the line
    /// can say what to write instead (ADR 0054).
    stop_at_eq: bool,
}

type Result<T> = std::result::Result<T, Diagnostic>;

impl<'a> Parser<'a> {
    fn new(src: &'a str, tokens: Vec<Token>) -> Self {
        Parser {
            src,
            tokens,
            pos: 0,
            imitations: Vec::new(),
            services: Vec::new(),
            dependencies: Vec::new(),
            conditions: Vec::new(),
            stop_at_eq: false,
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
            self.no_trailing_for_each()?;
            Ok(ItemKind::State { name, init })
        } else if self.eat_word("random") {
            let name = self.ident("a name")?;
            self.expect_tok(Tok::Eq, "`=`")?;
            let sources = self.alternatives()?;
            Ok(ItemKind::Random { name, sources })
        } else if self.eat_word("let") {
            let (name, value) = self.let_line()?;
            Ok(ItemKind::Let { name, value })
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
        } else if self.is_word("expect") {
            Err(Diagnostic::new(
                self.peek().span.clone(),
                "an `expect` line stands in an action; to rule out a status for every response, state the status in each action's `expect response` line (ADR 0040)",
            ))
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
                let expr = self.expr()?;
                self.no_trailing_for_each()?;
                conditions.push(Condition { comments, expr });
            }
        } else {
            Err(self.unexpected(
                "`service`, `protocol`, `dependency`, `state`, `random`, `let`, `action` or `invariant`",
            ))
        }
    }

    /// What follows `let`: `<name> = <expression>` (ADR 0054).
    fn let_line(&mut self) -> Result<(Ident, Expr)> {
        let name = self.ident("a name")?;
        self.expect_tok(Tok::Eq, "`=`")?;
        let value = self.expr()?;
        self.no_trailing_for_each()?;
        Ok((name, value))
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

    /// A `dependency` block, after its keyword (ADR 0038, 0045).
    fn dependency(&mut self) -> Result<ItemKind> {
        let name = self.ident("a dependency name")?;
        self.expect_tok(Tok::LBrace, "`{`")?;
        let comments = self.comments();
        if !comments.is_empty() {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a dependency's first line is `imitate <imitation> at \"<host>:<port>\"`, `run \"<image>\" at \"<host>:<port>\"` or `specification \"<file>\"`; put comments about it above the block",
            ));
        }
        if self.eat_word("run") {
            return self.run_dependency(name);
        }
        if self.eat_word("specification") {
            return self.spec_dependency(name);
        }
        if !self.is_word("imitate") {
            return Err(self.unexpected("`imitate <imitation> at \"<host>:<port>\"`, `run \"<image>\" at \"<host>:<port>\"` or `specification \"<file>\"`"));
        }
        self.expect_word("imitate")?;
        // How a dependency described by a specification is played is the run's choice (ADR 0064).
        if let Tok::Str(_) = self.peek().tok {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a dependency described by a specification starts with `specification \"<file>\"`; whether it is imitated or run live is the run's choice (ADR 0064)",
            ));
        }
        let imitation = self.ident("an imitation, such as `sqs`")?;
        if self.is_word("on") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "an imitation listens `at` an address, as in `imitate sqs at \"sqs.test:80\"` (ADR 0040)",
            ));
        }
        self.expect_word("at")?;
        let at = self.expr()?;
        let mut entries = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(ItemKind::Dependency(Box::new(Dependency {
                    name,
                    plays: Plays::Imitate { imitation, entries },
                    at: Some(at),
                    trailing: comments,
                })));
            }
            entries.push(self.block_entry(comments)?);
        }
    }

    /// A dependency described by a specification, after `specification` (ADR 0031, 0064): the file, where it is reached,
    /// and a value for each of its settings.
    fn spec_dependency(&mut self, name: Ident) -> Result<ItemKind> {
        let file = self.expr()?;
        // The framework places its ports (ADR 0062); an `at` is read only so that the checker can say so.
        let at = if self.eat_word("at") {
            Some(self.expr()?)
        } else {
            None
        };
        let mut settings = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(ItemKind::Dependency(Box::new(Dependency {
                    name,
                    plays: Plays::Spec { file, settings },
                    at,
                    trailing: comments,
                })));
            }
            let setting = self.ident("a setting of the specification, or `}`")?;
            self.expect_tok(Tok::Eq, "`=`")?;
            settings.push(SettingLine {
                comments,
                name: setting,
                value: self.expr()?,
            });
        }
    }

    /// A dependency run from its own image, after `run` (ADR 0045): the image, where it is reached, the
    /// entries of a `service` block that say what runs, and at most one `setup` block.
    fn run_dependency(&mut self, name: Ident) -> Result<ItemKind> {
        let image = self.expr()?;
        self.expect_word("at")?;
        let at = self.expr()?;
        let mut entries = Vec::new();
        let mut setups: Vec<Setup> = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(ItemKind::Dependency(Box::new(Dependency {
                    name,
                    plays: Plays::Run {
                        image,
                        entries,
                        setups,
                    },
                    at: Some(at),
                    trailing: comments,
                })));
            }
            let start = self.peek().span.start;
            if self.is_word("setup") {
                if !setups.is_empty() {
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        "a dependency has at most one `setup` block, which can set up every dependency",
                    ));
                }
                self.next();
                setups.push(self.setup(comments, start)?);
                continue;
            }
            if self.is_word("platform") {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "a dependency run from an image has no platform: it is reached at the address after `at` (ADR 0045)",
                ));
            }
            let kind = self.service_entry()?;
            entries.push(ServiceEntry {
                comments,
                kind,
                span: start..self.prev_end(),
            });
        }
    }

    /// A `setup` block, after its keyword (ADR 0045): the entries of a `service` block that say what runs,
    /// and `output <name>` lines.
    fn setup(&mut self, comments: Vec<String>, start: usize) -> Result<Setup> {
        self.expect_tok(Tok::LBrace, "`{`")?;
        let mut entries = Vec::new();
        let mut outputs = Vec::new();
        loop {
            let line_comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(Setup {
                    comments,
                    entries,
                    outputs,
                    trailing: line_comments,
                    span: start..self.prev_end(),
                });
            }
            if self.eat_word("output") {
                let name = self.ident("an output's name")?;
                outputs.push(OutputLine {
                    comments: line_comments,
                    name,
                });
                continue;
            }
            if self.is_word("platform") {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "a setup is a program run once, and has no platform (ADR 0045)",
                ));
            }
            let entry_start = self.peek().span.start;
            let kind = self.service_entry()?;
            entries.push(ServiceEntry {
                comments: line_comments,
                kind,
                span: entry_start..self.prev_end(),
            });
        }
    }

    /// A `platform` block, after its keyword (ADR 0043).
    fn platform(&mut self) -> Result<Platform> {
        let name = self.ident("a platform, such as `server`")?;
        self.expect_tok(Tok::LBrace, "`{`")?;
        let mut entries = Vec::new();
        loop {
            let comments = self.comments();
            if self.peek().tok == Tok::RBrace {
                self.next();
                return Ok(Platform {
                    name,
                    entries,
                    trailing: comments,
                });
            }
            entries.push(self.block_entry(comments)?);
        }
    }

    /// A line of a `dependency` or `platform` block: `<setting> = <value>`, or a resource, as
    /// `<kind> <name> { <setting> = <value> … }`, `<kind> <name> = <value>` or `<kind> <name>` (ADR 0043).
    fn block_entry(&mut self, comments: Vec<String>) -> Result<BlockEntry> {
        let word = self.ident("a setting, a resource, or `}`")?;
        if self.peek().tok == Tok::Eq {
            self.next();
            return Ok(BlockEntry::Setting(SettingLine {
                comments,
                name: word,
                value: self.expr()?,
            }));
        }
        let resource = self.ident("a resource name after its kind, or `=` after a setting")?;
        let mut value = None;
        let mut settings = Vec::new();
        let mut trailing = Vec::new();
        if self.peek().tok == Tok::Eq {
            self.next();
            value = Some(self.expr()?);
        } else if self.peek().tok == Tok::LBrace {
            self.next();
            trailing = loop {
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
        }
        Ok(BlockEntry::Resource(ResourceBlock {
            comments,
            kind: word,
            name: resource,
            value,
            settings,
            trailing,
        }))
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
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "a port is a resource of the service's platform, as in `platform server { port api = 8080 }` (ADR 0043)",
                ));
            }
            "platform" => {
                self.next();
                EntryKind::Platform(self.platform()?)
            }
            "ready_timeout" => {
                self.next();
                EntryKind::ReadyTimeout(value(self)?)
            }
            "memory_limit" => {
                self.next();
                EntryKind::MemoryLimit(value(self)?)
            }
            "setting" => {
                self.next();
                EntryKind::Setting(self.ident("the setting's name")?)
            }
            _ => {
                return Err(self.unexpected(
                    "`image`, `layer`, `workdir`, `command`, `env`, `ready_timeout`, `memory_limit`, `setting`, `platform` or `}`",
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
            let mut name = self.ident("a `random` definition")?;
            // A dependency's own definition, `<dependency>.<random>` (ADR 0031).
            if self.peek().tok == Tok::Dot {
                self.next();
                let inner = self.ident("a `random` definition of the dependency")?;
                name = Ident {
                    name: format!("{}.{}", name.name, inner.name),
                    span: name.span.start..inner.span.end,
                };
            }
            SourceKind::Ref(name)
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
                format!(
                    "an action's request starts with `do`, as in `do http GET \"/\" to {}` (ADR 0039)",
                    self.port_example()
                ),
            ));
        }
        if self.eat_word("do") {
            self.stimulus()
        } else if self.eat_word("expect") {
            self.expectation()
        } else if self.is_word("eventually") {
            self.eventually()
        } else if self.eat_word("when") {
            let cond = self.expr()?;
            self.no_trailing_for_each()?;
            self.expect_tok(Tok::Arrow, "`->`")?;
            Ok(StmtKind::When(cond, self.outcome()?))
        } else if self.eat_word("otherwise") {
            self.expect_tok(Tok::Arrow, "`->`")?;
            Ok(StmtKind::Otherwise(self.outcome()?))
        } else if self.eat_word("let") {
            let (name, value) = self.let_line()?;
            Ok(StmtKind::Let(name, value))
        } else if self.eat_word("afterwards") {
            self.stop_at_eq = true;
            let e = self.expr();
            self.stop_at_eq = false;
            let e = e?;
            if self.peek().tok == Tok::Eq {
                self.next();
                let value = self.expr()?;
                let (l, r) = (crate::format::expr(&e), crate::format::expr(&value));
                return Err(Diagnostic::new(
                    e.span.start..value.span.end,
                    format!(
                        "`=` gives a value, and an `afterwards` line says what a state becomes; write `{l} becomes {r}`"
                    ),
                ));
            }
            if self.eat_word("becomes") {
                let value = self.expr()?;
                Ok(StmtKind::Afterwards(Post::Becomes(e, value)))
            } else {
                Ok(StmtKind::Afterwards(Post::Fact(e)))
            }
        } else if self.peek().tok == Tok::LBrace {
            Ok(StmtKind::Alternatives(self.alternative_blocks()?))
        } else if self.is_word("for") {
            let each = self.each()?;
            if self.peek().tok != Tok::LBrace {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "`for each` repeats the lines in the braces after it, as in `for each k in x { … }`; for a condition on every element, write `all(<condition> for each k in x)` (ADR 0040)",
                ));
            }
            Ok(StmtKind::ForEach(each, self.block()?))
        } else {
            Err(self.unexpected(
                "`do`, `expect`, `eventually`, `when`, `otherwise`, `let`, `afterwards`, `for each` or `}`",
            ))
        }
    }

    /// A port of the service, as a request names it, for messages.
    fn port_example(&self) -> String {
        format!(
            "{}.api",
            self.services.first().map_or("<service>", String::as_str)
        )
    }

    /// What follows `do`: the one thing pbt does in an action (ADR 0039).
    fn stimulus(&mut self) -> Result<StmtKind> {
        // `clock` follows `do` only here, so it stays usable as a name.
        for word in ["close", "disconnect"] {
            if self.is_word(word) {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    format!(
                        "a subscription is ended by its protocol, as in `do graphql {word} s` (ADR 0040)"
                    ),
                ));
            }
        }
        if self.eat_word("clock") {
            self.expect_word("advance")?;
            return Ok(StmtKind::Advance(self.expr()?));
        }
        if self.imitation_follows() {
            let op = self.operation()?;
            let with = self.with_fields()?;
            return Ok(StmtKind::Operation(Operation { with, ..op }));
        }
        let protocol = self.ident("a protocol, an imitation or `clock`")?;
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
        // `close` and `disconnect` follow a protocol with sessions only here, so they stay usable as names
        // (ADR 0034, 0048).
        if adapter.declaration().session.is_some() {
            for closing in [Closing::Close, Closing::Disconnect] {
                if self.eat_word(closing.word()) {
                    return Ok(StmtKind::Close(protocol, self.expr()?, closing));
                }
            }
        }
        let head = self.head(adapter.declaration())?;
        let example = self.port_example();
        if self.is_word("on") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                format!(
                    "a request goes `to` a port of the service, named with the service, as in `to {example}` (ADR 0040)"
                ),
            ));
        }
        self.expect_word("to")?;
        let service = self.ident("the service")?;
        let port = if self.peek().tok == Tok::Dot {
            self.next();
            let mut port = self.ident("a port of the service")?;
            // A port of one of the services of a dependency imitated from a specification (ADR 0061).
            if self.peek().tok == Tok::Dot {
                self.next();
                let inner = self.ident("a port of the dependency's service")?;
                port = Ident {
                    name: format!("{}.{}", port.name, inner.name),
                    span: port.span.start..inner.span.end,
                };
            }
            Some(port)
        } else if self.dependencies.contains(&service.name) {
            // A dependency run from an image is reached at its one address (ADR 0045); the checker
            // refuses any other dependency.
            None
        } else {
            return Err(Diagnostic::new(
                service.span.clone(),
                format!("a port is named with its service, as in `to {example}` (ADR 0040)"),
            ));
        };
        let with = self.with_fields()?;
        Ok(StmtKind::Request(Request {
            protocol,
            head,
            service,
            port,
            with,
        }))
    }

    /// `<imitation> <name> <head> [to|from <dependency>.<resource>]` (ADR 0038, 0040), without the fields,
    /// which follow `within` on an effect line.
    fn operation(&mut self) -> Result<Operation> {
        let imitation = self.ident("an imitation")?;
        let name = self.ident("one of the imitation's operations")?;
        let mut head = Vec::new();
        let ends = |p: &Self| {
            matches!(p.peek().tok, Tok::Comma | Tok::RBrace | Tok::Eof)
                || [
                    "on",
                    "to",
                    "from",
                    "with",
                    "within",
                    "where",
                    "expect",
                    "when",
                    "otherwise",
                    "afterwards",
                    "for",
                    "do",
                ]
                .iter()
                .any(|w| p.is_word(w))
        };
        while !ends(self) {
            head.push(self.expr()?);
        }
        if self.is_word("on") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a resource is named with its dependency after `to` or `from`, as in `to sqs.orders` (ADR 0040)",
            ));
        }
        let place = if self.is_word("to") || self.is_word("from") {
            let t = self.next();
            let word = Ident {
                name: self.src[t.span.clone()].to_string(),
                span: t.span,
            };
            let dependency = self.ident("a dependency")?;
            if self.peek().tok != Tok::Dot {
                return Err(Diagnostic::new(
                    dependency.span.clone(),
                    format!(
                        "a resource is named with its dependency, as in `{} sqs.{}` (ADR 0040)",
                        word.name, dependency.name
                    ),
                ));
            }
            self.next();
            let resource = self.ident("a resource of the dependency")?;
            Some(Place {
                word,
                dependency,
                resource,
            })
        } else {
            None
        };
        Ok(Operation {
            imitation,
            name,
            head,
            place,
            with: Vec::new(),
        })
    }

    /// `{ … } or { … } …`: alternative outcomes (ADR 0031).
    fn alternative_blocks(&mut self) -> Result<Vec<Block>> {
        let mut blocks = vec![self.block()?];
        while self.eat_word("or") {
            if self.peek().tok != Tok::LBrace {
                return Err(self.unexpected("`{`, another alternative"));
            }
            blocks.push(self.block()?);
        }
        if blocks.len() == 1 {
            return Err(self.unexpected(
                "`or` and another block: braces among a block's lines are alternatives, `{ … } or { … }`",
            ));
        }
        Ok(blocks)
    }

    /// What follows a rule's `->`.
    fn outcome(&mut self) -> Result<Outcome> {
        if self.peek().tok == Tok::LBrace {
            let block = self.block()?;
            if !self.is_word("or") {
                return Ok(Outcome::Block(block));
            }
            let mut blocks = vec![block];
            while self.eat_word("or") {
                if self.peek().tok != Tok::LBrace {
                    return Err(self.unexpected("`{`, another alternative"));
                }
                blocks.push(self.block()?);
            }
            return Ok(Outcome::Alternatives(blocks));
        }
        if !self.is_word("expect") {
            return Err(self.unexpected("`expect response` or `{`"));
        }
        self.next();
        if !self.eat_word("response") {
            let message = if self.effect_follows() {
                "a rule written on one line expects only the response; put effects in a block, `-> { … }`"
            } else {
                "an `expect` line names what it checks, as in `-> expect response with status 200` (ADR 0040)"
            };
            return Err(Diagnostic::new(self.peek().span.clone(), message));
        }
        Ok(Outcome::Line(self.response()?))
    }

    /// Whether the `expect` just read is about an effect (ADR 0021).
    fn effect_follows(&self) -> bool {
        ["file", "connection", "http"]
            .iter()
            .any(|w| self.is_word(w))
            || self.imitation_follows()
            || (["event", "end"].iter().any(|w| self.is_word(w))
                && *self.peek_at(1) == Tok::Ident("on".into()))
    }

    /// Whether an imitation's name is next. A dependency's name is read as one too, so that the checker
    /// can say which imitation the line should name.
    fn imitation_follows(&self) -> bool {
        matches!(&self.peek().tok, Tok::Ident(w) if self.imitations.contains(w) || self.dependencies.contains(w))
    }

    /// `eventually <expect line> [-> { … }]` (ADR 0052).
    fn eventually(&mut self) -> Result<StmtKind> {
        let word = self.expect_word("eventually")?;
        if !self.eat_word("expect") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "`eventually` comes before an `expect` line for an effect, as in `eventually expect http POST \"/hooks\" to \"hooks.test:80\"` (ADR 0052)",
            ));
        }
        self.conditions.clear();
        if self.is_word("response") || !self.effect_follows() {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "`eventually` is for an effect that may come after later steps; a response comes in its own step (ADR 0052)",
            ));
        }
        let mut effect = self.effect()?;
        effect.eventually = Some(word);
        if self.peek().tok == Tok::Arrow {
            self.next();
            if self.peek().tok != Tok::LBrace {
                return Err(
                    self.unexpected("`{`, the lines for what the receiver does each time it comes")
                );
            }
            effect.block = Some(self.block()?);
        }
        Ok(StmtKind::Effect(Box::new(effect)))
    }

    /// The line after `expect`.
    fn expectation(&mut self) -> Result<StmtKind> {
        self.conditions.clear();
        if self.eat_word("response") {
            return Ok(StmtKind::Expect(self.response()?));
        }
        if self.effect_follows() {
            return Ok(StmtKind::Effect(Box::new(self.effect()?)));
        }
        Err(Diagnostic::new(
            self.peek().span.clone(),
            "an `expect` line names what it checks: `expect response with …` for what came back from the `do` line, or an effect, such as `expect file …`, `expect http …` or `expect event on …` (ADR 0040)",
        ))
    }

    /// `expect response`'s line, after its head.
    fn response(&mut self) -> Result<Expect> {
        let Tail {
            within,
            with: fields,
            answered,
            where_,
        } = self.tail()?;
        if let Some((name, _)) = answered.first() {
            return Err(Diagnostic::new(
                name.span.clone(),
                "`answered with` checks what the service got back for a request it sent; `expect response` itself checks what came back to pbt (ADR 0031)",
            ));
        }
        Ok(Expect {
            fields,
            within,
            where_,
        })
    }

    /// `[within <duration>] [with <field> <value>, …] [answered with <field> <pattern>, …]` after an `expect`
    /// line's head (ADR 0031, 0040), with the conditions after the line's `any`s, joined with `and`
    /// (ADR 0042).
    fn tail(&mut self) -> Result<Tail> {
        if self.peek().tok == Tok::Comma {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a line's fields follow `with`, as in `expect file created at p with contents v`; a comma separates the fields (ADR 0040)",
            ));
        }
        let within = if self.eat_word("within") {
            Some(self.expr()?)
        } else {
            None
        };
        let with = self.with_fields()?;
        if self.is_word("within") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "`within` comes after the line's head, before `with`, as in `expect response within 50ms with status 200` (ADR 0040)",
            ));
        }
        let answered = if self.eat_word("answered") {
            if !self.is_word("with") {
                return Err(self.unexpected("`with` after `answered`"));
            }
            self.with_fields()?
        } else {
            Vec::new()
        };
        if self.is_word("where") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a condition follows the `any` it constrains, as in `\"id\": any id where id > 0` (ADR 0042)",
            ));
        }
        let where_ = std::mem::take(&mut self.conditions)
            .into_iter()
            .reduce(|a, b| {
                let span = a.span.start..b.span.end;
                Expr {
                    kind: ExprKind::Binary(BinOp::And, Box::new(a), Box::new(b)),
                    span,
                }
            });
        Ok(Tail {
            within,
            with,
            answered,
            where_,
        })
    }

    /// An effect line, after `expect`.
    fn effect(&mut self) -> Result<Effect> {
        let to = |p: &mut Self, what: &str| -> Result<Expr> {
            if p.is_word("on") {
                return Err(Diagnostic::new(
                    p.peek().span.clone(),
                    format!(
                        "the service sends {what} `to` a destination, as in `to \"hooks.test:80\"` (ADR 0040)"
                    ),
                ));
            }
            p.expect_word("to")?;
            p.expr()
        };
        enum Head {
            File(pbt_runner::FileChange, Expr),
            Http(Ident, Expr, Option<Expr>, Option<Ident>),
            Connection(Expr),
            Event(Expr, bool),
            Dependency(Operation),
        }
        let head = if self.imitation_follows() {
            Head::Dependency(self.operation()?)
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
            Head::File(change, self.expr()?)
        } else if self.eat_word("connection") {
            Head::Connection(to(self, "a connection")?)
        } else if self.eat_word("event") || self.is_word("end") {
            let end = self.eat_word("end");
            self.expect_word("on")?;
            Head::Event(self.expr()?, end)
        } else {
            self.expect_word("http")?;
            let http = protocol::adapter("http").expect("http is built in");
            let mut head = self.head(http.declaration())?.into_iter();
            let (Some(HeadArg::Word(method)), Some(HeadArg::Expr(path))) =
                (head.next(), head.next())
            else {
                unreachable!("http's head is a method and a path")
            };
            // A dependency's specification sends to a URL, without `to` (ADR 0031).
            let destination = if self.is_word("to") || self.is_word("on") {
                Some(to(self, "a request")?)
            } else {
                None
            };
            let from = if self.eat_word("from") {
                Some(self.ident("who sends it: a service or a dependency")?)
            } else {
                None
            };
            Head::Http(method, path, destination, from)
        };
        let Tail {
            within,
            with,
            answered,
            where_,
        } = self.tail()?;
        if let (Some((name, _)), false) = (answered.first(), matches!(head, Head::Http(..))) {
            return Err(Diagnostic::new(
                name.span.clone(),
                "`answered with` checks the answer to a request the service sent, on an `expect http` line (ADR 0031)",
            ));
        }
        // The one field a line of this kind has, if it is given.
        let only = |with: Vec<(Ident, Expr)>, field: &str, what: &str| -> Result<Option<Expr>> {
            let mut out = None;
            for (name, value) in with {
                if name.name != field {
                    return Err(Diagnostic::new(
                        name.span,
                        format!(
                            "`{}` cannot be checked on {what}; only `{field}` can",
                            name.name
                        ),
                    ));
                }
                out = Some(value);
            }
            Ok(out)
        };
        let kind = match head {
            Head::Dependency(op) => EffectKind::Dependency(Box::new(Operation { with, ..op })),
            Head::File(change, path) => {
                let contents = only(with, "contents", "a file")?;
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
            }
            Head::Connection(destination) => EffectKind::Connection {
                destination,
                contents: only(with, "contents", "a connection")?,
            },
            Head::Http(method, path, destination, from) => EffectKind::Http {
                method,
                path,
                destination,
                from,
                fields: with,
                answered,
            },
            Head::Event(handle, false) => EffectKind::Event {
                handle,
                fields: with,
            },
            Head::Event(handle, true) => EffectKind::End {
                handle,
                fields: with,
            },
        };
        Ok(Effect {
            kind,
            within,
            where_,
            each: None,
            eventually: None,
            block: None,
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

    /// `with <field> <value>, …`, if it is there (ADR 0040).
    fn with_fields(&mut self) -> Result<Vec<(Ident, Expr)>> {
        let mut out = Vec::new();
        if !self.eat_word("with") {
            return Ok(out);
        }
        loop {
            let name = self.ident("a field")?;
            let value = self.expr()?;
            out.push((name, value));
            if self.peek().tok != Tok::Comma {
                return Ok(out);
            }
            self.next();
            if self.is_word("within") {
                return Err(Diagnostic::new(
                    self.peek().span.clone(),
                    "`within` comes after the line's head, before `with`, as in `expect response within 50ms with status 200` (ADR 0040)",
                ));
            }
        }
    }

    /// An expression. `for each` after it belongs to what is around it: the brackets of `[…]`, `sum(…)` or
    /// `all(…)`, or a block it repeats (ADR 0040).
    pub(crate) fn expr(&mut self) -> Result<Expr> {
        self.binary(BinOp::Or.precedence())
    }

    /// Reports a `for each` after an expression where it cannot follow one (ADR 0040).
    fn no_trailing_for_each(&self) -> Result<()> {
        if self.is_word("for") && *self.peek_at(1) == Tok::Ident("each".into()) {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "a condition on every element is written `all(<condition> for each k in x)`, and a list of values `[<value> for each k in x]` (ADR 0040)",
            ));
        }
        Ok(())
    }

    /// `for each <name> in <collection> [if <condition>]` (ADR 0040).
    fn each(&mut self) -> Result<Each> {
        self.expect_word("for")?;
        self.expect_word("each")?;
        let name = self.ident("a name for each element")?;
        self.expect_word("in")?;
        let collection = self.expr()?;
        if self.is_word("where") {
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                "`for each` keeps the elements that meet a condition after `if`, as in `for each k in x if …`; `where` is a condition an `expect` line must meet (ADR 0040)",
            ));
        }
        let filter = if self.eat_word("if") {
            Some(self.expr()?)
        } else {
            None
        };
        Ok(Each {
            name,
            collection,
            filter,
        })
    }

    /// `for each …` after `body`, inside brackets.
    fn binder(&mut self, body: Expr) -> Result<Binder> {
        let each = self.each()?;
        Ok(Binder {
            body,
            name: each.name,
            collection: each.collection,
            filter: each.filter,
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
                Tok::EqEq => BinOp::Eq,
                Tok::Eq if self.stop_at_eq => return Ok(left),
                Tok::Eq => {
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        "`=` gives a value; to compare, write `==` (ADR 0054)",
                    ));
                }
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
                if let Tok::EqEq | Tok::Ne | Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge = self.peek().tok
                {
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
            let mut resource = self.ident("a resource of the dependency")?;
            // A port of one of the services of a dependency imitated from a specification,
            // `<dependency>.<service>.<port>`, is read as the resource `<service>.<port>` (ADR 0061).
            if self.peek().tok == Tok::Dot {
                self.next();
                let port = self.ident("a port of the dependency's service")?;
                resource = Ident {
                    name: format!("{}.{}", resource.name, port.name),
                    span: resource.span.start..port.span.end,
                };
            }
            let span = e.span.start..resource.span.end;
            e = Expr {
                kind: ExprKind::Read(dependency, Box::new(resource)),
                span,
            };
        }
        while self.peek().tok == Tok::LBracket {
            self.next();
            let index = self.expr()?;
            self.no_trailing_for_each()?;
            let end = self.expect_tok(Tok::RBracket, "`]`")?.end;
            let span = e.span.start..end;
            e = Expr {
                kind: ExprKind::Index(Box::new(e), Box::new(index)),
                span,
            };
        }
        if self.is_word("as") {
            let form = if *self.peek_at(1) == Tok::Ident("unix".into()) {
                Form::UnixSeconds
            } else {
                Form::Seconds
            };
            return Err(Diagnostic::new(
                self.peek().span.clone(),
                format!(
                    "a conversion is an operation on the value, as in `{}({})` (ADR 0040)",
                    form.as_str(),
                    crate::format::expr(&e)
                ),
            ));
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
                self.no_trailing_for_each()?;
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
                let mut each = None;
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
                    let item = self.expr()?;
                    // One element with `for each` is the list of its values (ADR 0028).
                    if items.is_empty() && self.is_word("for") {
                        each = Some(self.binder(item)?);
                        break;
                    }
                    self.no_trailing_for_each()?;
                    items.push(item);
                    if self.peek().tok != Tok::Comma {
                        break;
                    }
                    self.next();
                }
                self.expect_tok(Tok::RBracket, "`,` or `]`")?;
                match each {
                    Some(b) => ExprKind::Each(Box::new(b)),
                    None => ExprKind::List { items, rest },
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
                let name = self.ident("a name for the value")?;
                let condition = if self.eat_word("where") {
                    let c = self.expr()?;
                    self.conditions.push(c.clone());
                    Some(Box::new(c))
                } else {
                    None
                };
                ExprKind::Any(name, condition)
            }
            Tok::Ident(w) if w == "new" => {
                self.next();
                ExprKind::New(self.ident("a name for what the step creates")?)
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
                    self.no_trailing_for_each()?;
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
            Tok::Ident(w) if w == "sum" && *self.peek_at(1) == Tok::Ident("of".into()) => {
                return Err(Diagnostic::new(
                    t.span.clone(),
                    "a sum is an operation on its elements, as in `sum(balances[k] for each k in balances)` (ADR 0040)",
                ));
            }
            // A name followed by `(` is a call, so the names of operations stay free (ADR 0040).
            Tok::Ident(w) if *self.peek_at(1) == Tok::LParen && !KEYWORDS.contains(&w.as_str()) => {
                let name = self.ident("an operation")?;
                self.call(name)?
            }
            Tok::Ident(_) => ExprKind::Name(self.ident("a value")?.name),
            _ => return Err(self.unexpected("a value")),
        };
        Ok(Expr {
            kind,
            span: t.span.start..self.prev_end(),
        })
    }

    /// An operation applied to its arguments, after its name (ADR 0040).
    fn call(&mut self, name: Ident) -> Result<ExprKind> {
        self.expect_tok(Tok::LParen, "`(`")?;
        let kind = match name.name.as_str() {
            "count" | "seconds" | "unix_seconds" => {
                let arg = Box::new(self.expr()?);
                self.no_trailing_for_each()?;
                if self.peek().tok == Tok::Comma {
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        format!("`{}` takes one argument", name.name),
                    ));
                }
                match name.name.as_str() {
                    "count" => ExprKind::Count(arg),
                    "seconds" => ExprKind::Convert(arg, Form::Seconds),
                    _ => ExprKind::Convert(arg, Form::UnixSeconds),
                }
            }
            "json" => {
                let arg = Box::new(self.expr()?);
                self.no_trailing_for_each()?;
                if self.peek().tok == Tok::Comma {
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        "`json` takes one argument",
                    ));
                }
                ExprKind::Json(arg)
            }
            "hmac_sha256" => {
                let key = Box::new(self.expr()?);
                self.no_trailing_for_each()?;
                if self.peek().tok != Tok::Comma {
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        "`hmac_sha256` takes a key and a text, as in `hmac_sha256(secret, body)`",
                    ));
                }
                self.next();
                let text = Box::new(self.expr()?);
                self.no_trailing_for_each()?;
                ExprKind::HmacSha256(key, text)
            }
            "sum" | "all" => {
                let body = self.expr()?;
                if !self.is_word("for") {
                    let example = if name.name == "sum" {
                        "`sum(balances[k] for each k in balances)`"
                    } else {
                        "`all(balances[k] >= 0 for each k in balances)`"
                    };
                    return Err(Diagnostic::new(
                        self.peek().span.clone(),
                        format!(
                            "`{}` takes a value for each element, as in {example}",
                            name.name
                        ),
                    ));
                }
                let b = Box::new(self.binder(body)?);
                if name.name == "sum" {
                    ExprKind::Sum(b)
                } else {
                    ExprKind::All(b)
                }
            }
            _ => {
                return Err(Diagnostic::new(
                    name.span,
                    format!(
                        "`{}` is not an operation; the operations are `count`, `seconds`, `unix_seconds`, `sum`, `all`, `json` and `hmac_sha256`",
                        name.name
                    ),
                ));
            }
        };
        self.expect_tok(Tok::RParen, "`)`")?;
        Ok(kind)
    }

    /// Parses the expression inside a string's `{…}`, which starts at byte `span.start` of the source.
    fn interpolation(&mut self, span: Span) -> Result<Expr> {
        let inner = &self.src[span.clone()];
        let shift = |mut d: Diagnostic| {
            d.span = d.span.start + span.start..d.span.end + span.start;
            d
        };
        let mut tokens = lex(inner).map_err(shift)?;
        for t in &mut tokens {
            t.span = t.span.start + span.start..t.span.end + span.start;
            // A string inside the interpolation has interpolations of its own (ADR 0031).
            if let Tok::Str(parts) = &mut t.tok {
                for part in parts {
                    if let StrTok::Interp(s) = part {
                        *s = s.start + span.start..s.end + span.start;
                    }
                }
            }
        }
        let mut p = Parser::new(self.src, tokens);
        p.imitations = self.imitations.clone();
        p.services = self.services.clone();
        p.dependencies = self.dependencies.clone();
        if p.peek().tok == Tok::Eof {
            return Err(Diagnostic::new(
                span.start.saturating_sub(1)..span.end + 1,
                "`{}` needs a value inside; write `\\{` for a literal brace",
            ));
        }
        // What is not a value, such as a route's `{proxy+}`, was most likely meant as text.
        let literal = |mut d: Diagnostic| {
            d.message.push_str(&format!(
                "; `{{{inner}}}` is read as an interpolation, so write `\\{{{inner}\\}}` for the text itself"
            ));
            d
        };
        let e = p.expr().map_err(literal)?;
        p.no_trailing_for_each().map_err(literal)?;
        if p.peek().tok != Tok::Eof {
            return Err(literal(p.unexpected("`}`")));
        }
        self.conditions.append(&mut p.conditions);
        Ok(e)
    }
}

/// What follows an `expect` line's head.
struct Tail {
    within: Option<Expr>,
    with: Vec<(Ident, Expr)>,
    answered: Vec<(Ident, Expr)>,
    where_: Option<Expr>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence() {
        let file = parse("state x = a == b and not c in d or e").unwrap();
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
  do http POST "/a" to s.api with body {"x": x}
  when x > 0 -> {
    expect response with status 201, body {"id": any id where id > 0, ...}
    afterwards s[id] becomes x
  }
  otherwise -> expect response with status 400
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
        assert!(matches!(fields[0].value.kind, ExprKind::Any(..)));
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
    fn operations_are_calls() {
        let file = parse("state x = unix_seconds(now + ttl) + seconds(d) + sum(m[k] for each k in m if k > 0) + count(m)").unwrap();
        let ItemKind::State { init, .. } = &file.items[0].kind else {
            panic!()
        };
        let ExprKind::Binary(BinOp::Add, l, count) = &init.kind else {
            panic!("{init:?}")
        };
        assert!(matches!(count.kind, ExprKind::Count(_)));
        let ExprKind::Binary(BinOp::Add, l, sum) = &l.kind else {
            panic!("{l:?}")
        };
        let ExprKind::Sum(b) = &sum.kind else {
            panic!("{sum:?}")
        };
        assert!(b.filter.is_some());
        let ExprKind::Binary(BinOp::Add, unix, secs) = &l.kind else {
            panic!("{l:?}")
        };
        assert!(matches!(unix.kind, ExprKind::Convert(_, Form::UnixSeconds)));
        assert!(matches!(secs.kind, ExprKind::Convert(_, Form::Seconds)));
        let file = parse("state count = 1\nstate y = all(m[k] > 0 for each k in m)").unwrap();
        let ItemKind::State { init, .. } = &file.items[1].kind else {
            panic!()
        };
        assert!(matches!(init.kind, ExprKind::All(_)));
        for (src, says) in [
            ("state x = ttl as seconds", "seconds(ttl)"),
            (
                "state x = (now + ttl) as unix seconds",
                "unix_seconds(now + ttl)",
            ),
            ("state x = sum of m[k] for each k in m", "sum(balances[k]"),
            ("state x = m[k] > 0 for each k in m", "all(<condition>"),
            ("state x = [k for each k in m where k > 0]", "`if`"),
            ("state x = minutes(d)", "is not an operation"),
        ] {
            let e = parse(src).unwrap_err();
            assert!(e.message.contains(says), "{src}: {}", e.message);
        }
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
    fn a_condition_follows_its_any_and_the_line_joins_them() {
        let src = r#"action a() {
  do http GET "/a" to s.api
  expect response with status any c where c < 500, body {"lo": any lo where lo <= hi, "hi": any hi}
}"#;
        let file = parse(src).unwrap();
        let ItemKind::Action { body, .. } = &file.items[0].kind else {
            panic!()
        };
        let StmtKind::Expect(e) = &body.stmts[1].kind else {
            panic!()
        };
        assert!(matches!(e.fields[0].1.kind, ExprKind::Any(_, Some(_))));
        let Some(Expr {
            kind: ExprKind::Binary(BinOp::And, first, second),
            ..
        }) = &e.where_
        else {
            panic!("{:?}", e.where_)
        };
        assert!(matches!(first.kind, ExprKind::Binary(BinOp::Lt, _, _)));
        assert!(matches!(second.kind, ExprKind::Binary(BinOp::Le, _, _)));

        let old = "action a() {\n  do http GET \"/a\" to s.api\n  expect response with body {\"id\": any id}\n  where id > 0\n}";
        let err = parse(old).unwrap_err();
        assert!(err.message.contains("follows the `any`"), "{}", err.message);
    }

    #[test]
    fn every_expect_line_has_a_head_and_within_comes_before_with() {
        let src = r#"action a() {
  do http GET "/a" to s.api
  expect response within 10ms + 1ms * n with status any c where c > n, body "{any b where b != c}"
  expect http POST "/e" to "h.test:80" within 50ms with body "x"
  expect file created at "/d/x" within 100ms with contents "x"
  expect connection to "h.test:443" within 1s
  for each k in ks if k > 0 {
    expect event on k within 1s with data {"a": k}
    afterwards m[k] becomes 1
  }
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
        for stmt in &body.stmts[2..5] {
            let StmtKind::Effect(e) = &stmt.kind else {
                panic!()
            };
            assert!(e.within.is_some(), "{stmt:?}");
        }
        let StmtKind::ForEach(each, block) = &body.stmts[5].kind else {
            panic!("{:?}", body.stmts[5])
        };
        assert!(each.filter.is_some());
        assert_eq!(block.stmts.len(), 2);
        for (src, says) in [
            ("action a() { expect status 200 }", "names what it checks"),
            (
                "action a() { expect response with status 200, within 1s }",
                "before `with`",
            ),
            (
                "action a() { expect file created at \"/x\", contents 1 }",
                "follow `with`",
            ),
            ("action a() { do http GET \"/\" on api }", "`to s.api`"),
            (
                "action a() { do http GET \"/\" to api }",
                "named with its service",
            ),
            ("action a() { do close s }", "do graphql close s"),
            ("action a() { do disconnect s }", "do graphql disconnect s"),
            (
                "state k = \"ANY /{proxy+}\"",
                "write `\\{proxy+\\}` for the text itself",
            ),
            ("expect response with status 200", "stands in an action"),
            (
                "action a() { expect response with status 200 for each k in m }",
                "braces",
            ),
        ] {
            let src = format!("service s {{ image = \"i\" }}\n{src}");
            let e = parse(&src).unwrap_err();
            assert!(e.message.contains(says), "{src}: {}", e.message);
        }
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
