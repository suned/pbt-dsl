//! A recursive-descent parser for the version 1 grammar (ADR 0012). It stops at the first error.

use crate::diag::Diagnostic;
use crate::lexer::{StrTok, Tok, Token, lex};
use crate::protocol;
use crate::syntax::*;

pub fn parse(src: &str) -> std::result::Result<File, Diagnostic> {
    let mut p = Parser::new(src, lex(src)?);
    p.file()
}

pub(crate) struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
}

type Result<T> = std::result::Result<T, Diagnostic>;

impl<'a> Parser<'a> {
    fn new(src: &'a str, tokens: Vec<Token>) -> Self {
        Parser {
            src,
            tokens,
            pos: 0,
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
        } else if self.eat_word("state") {
            let name = self.ident("a state name")?;
            self.expect_tok(Tok::Eq, "`=`")?;
            let init = self.expr()?;
            Ok(ItemKind::State { name, init })
        } else if self.eat_word("random") {
            let name = self.ident("a name")?;
            self.expect_tok(Tok::Eq, "`=`")?;
            let mut sources = vec![self.source()?];
            while self.eat_word("or") {
                sources.push(self.source()?);
            }
            Ok(ItemKind::Random { name, sources })
        } else if self.eat_word("action") {
            let name = self.ident("an action name")?;
            self.expect_tok(Tok::LParen, "`(`")?;
            let mut params = Vec::new();
            if self.peek().tok != Tok::RParen {
                loop {
                    let name = self.ident("an argument name")?;
                    self.expect_word("from")?;
                    let from = self.ident("the name of a `random` definition")?;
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
        } else if self.eat_word("invariant") {
            let name = self.ident("an invariant name")?;
            let body = self.block()?;
            Ok(ItemKind::Invariant { name, body })
        } else {
            Err(self.unexpected("`service`, `state`, `random`, `action` or `invariant`"))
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
            _ => {
                return Err(self.unexpected(
                    "`image`, `layer`, `workdir`, `command`, `env`, `port`, `ready_timeout` or `}`",
                ));
            }
        };
        Ok(kind)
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
            } else {
                SourceKind::Text
            }
        } else {
            return Err(self.unexpected("`earlier` or `text`"));
        };
        Ok(Source {
            kind,
            span: start..self.prev_end(),
        })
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
        if self.eat_word("request") {
            let protocol = self.ident("a protocol")?;
            let (form, port) = match protocol.name.as_str() {
                "http" => protocol::http::parse(self)?,
                other => {
                    return Err(Diagnostic::new(
                        protocol.span.clone(),
                        format!("unknown protocol `{other}`; version 1 supports `http`"),
                    ));
                }
            };
            Ok(StmtKind::Request(Request {
                protocol,
                form,
                port,
            }))
        } else if self.eat_word("expect") {
            Ok(StmtKind::Expect(self.expect_fields()?))
        } else if self.eat_word("when") {
            let cond = self.expr()?;
            self.expect_tok(Tok::Arrow, "`->`")?;
            self.expect_word("expect")?;
            Ok(StmtKind::When(cond, self.expect_fields()?))
        } else if self.eat_word("otherwise") {
            self.expect_tok(Tok::Arrow, "`->`")?;
            self.expect_word("expect")?;
            Ok(StmtKind::Otherwise(self.expect_fields()?))
        } else if self.eat_word("afterwards") {
            Ok(StmtKind::Afterwards(self.expr()?))
        } else {
            Err(self.unexpected("`request`, `expect`, `when`, `otherwise`, `afterwards` or `}`"))
        }
    }

    fn expect_fields(&mut self) -> Result<Expect> {
        let mut fields = Vec::new();
        loop {
            let name = self.ident("a response field")?;
            let value = self.expr()?;
            fields.push((name, value));
            if self.peek().tok != Tok::Comma {
                return Ok(Expect { fields });
            }
            self.next();
        }
    }

    pub(crate) fn expr(&mut self) -> Result<Expr> {
        self.binary(BinOp::Or.precedence())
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
                let right = self.unary()?;
                if let Tok::Eq | Tok::Ne = self.peek().tok {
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
            Tok::LBracket => {
                self.next();
                let mut items = Vec::new();
                while self.peek().tok != Tok::RBracket {
                    items.push(self.expr()?);
                    if self.peek().tok != Tok::Comma {
                        break;
                    }
                    self.next();
                }
                self.expect_tok(Tok::RBracket, "`,` or `]`")?;
                ExprKind::List(items)
            }
            Tok::Ident(w) if w == "empty" => {
                self.next();
                self.expect_word("map")?;
                ExprKind::EmptyMap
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
        let StmtKind::Afterwards(e) = &body.stmts[0].kind else {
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
