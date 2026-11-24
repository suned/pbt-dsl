//! Splits a specification into tokens. Newlines are not tokens: every statement starts with a keyword, so
//! the parser never needs them. Comments are tokens, because the formatter keeps them.

use crate::diag::Diagnostic;
use crate::syntax::{DurationUnit, SizeUnit, Span};

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Num(i64),
    /// A number with a unit, such as `10s`.
    Duration(u64, DurationUnit),
    /// A number with a unit of memory, such as `40MiB` (ADR 0030).
    Size(u64, SizeUnit),
    Str(Vec<StrTok>),
    /// `"""…"""`, its text with the common indentation removed, and where each of its lines starts in the
    /// source (ADR 0033).
    Raw {
        text: String,
        lines: Vec<usize>,
    },
    /// A regular expression after `matching`, without its slashes.
    Regex(String),
    /// A `//` comment on a line of its own, with its text after the slashes.
    Comment(String),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Colon,
    /// `...`, the rest of a JSON object.
    Ellipsis,
    /// `.`, between a dependency and one of its resources (ADR 0038).
    Dot,
    /// `=`, which gives a name or a setting its value (ADR 0054).
    Eq,
    /// `==`, which compares (ADR 0054).
    EqEq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Arrow,
    Eof,
}

/// A piece of a string literal: literal text, or the source range of a `{…}` interpolation.
#[derive(Debug, Clone, PartialEq)]
pub enum StrTok {
    Lit(String),
    Interp(Span),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub fn lex(src: &str) -> Result<Vec<Token>, Diagnostic> {
    Lexer {
        src,
        pos: 0,
        tokens: Vec::new(),
        line_has_token: false,
    }
    .run()
}

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    /// Whether a token has been seen on the current line, which makes a comment a trailing one.
    line_has_token: bool,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek2(&self) -> Option<char> {
        self.src[self.pos..].chars().nth(1)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn push(&mut self, tok: Tok, start: usize) {
        self.tokens.push(Token {
            tok,
            span: start..self.pos,
        });
        self.line_has_token = true;
    }

    fn after_matching(&self) -> bool {
        matches!(self.tokens.last(), Some(Token { tok: Tok::Ident(w), .. }) if w == "matching")
    }

    fn run(mut self) -> Result<Vec<Token>, Diagnostic> {
        while let Some(c) = self.peek() {
            let start = self.pos;
            match c {
                '\n' => {
                    self.bump();
                    self.line_has_token = false;
                }
                c if c.is_whitespace() => {
                    self.bump();
                }
                '/' if self.peek2() == Some('/') => {
                    if self.line_has_token {
                        let end = self.src[start..]
                            .find('\n')
                            .map_or(self.src.len(), |i| start + i);
                        return Err(Diagnostic::new(
                            start..end,
                            "a comment must be on a line of its own",
                        ));
                    }
                    let end = self.src[start..]
                        .find('\n')
                        .map_or(self.src.len(), |i| start + i);
                    let text = self.src[start + 2..end].trim_end().to_string();
                    self.pos = end;
                    self.tokens.push(Token {
                        tok: Tok::Comment(text),
                        span: start..end,
                    });
                }
                '/' if self.after_matching() => self.regex()?,
                '"' if self.src[self.pos..].starts_with("\"\"\"") => self.raw()?,
                '"' => self.string()?,
                c if c.is_ascii_digit() => {
                    while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.bump();
                    }
                    let n: i64 = self.src[start..self.pos].parse().map_err(|_| {
                        Diagnostic::new(start..self.pos, "this number is too large")
                    })?;
                    let unit_start = self.pos;
                    while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                        self.bump();
                    }
                    let tok = match &self.src[unit_start..self.pos] {
                        "" => Tok::Num(n),
                        "ms" => Tok::Duration(n as u64, DurationUnit::Ms),
                        "s" => Tok::Duration(n as u64, DurationUnit::S),
                        "m" => Tok::Duration(n as u64, DurationUnit::M),
                        "h" => Tok::Duration(n as u64, DurationUnit::H),
                        "B" => Tok::Size(n as u64, SizeUnit::B),
                        "KiB" => Tok::Size(n as u64, SizeUnit::KiB),
                        "MiB" => Tok::Size(n as u64, SizeUnit::MiB),
                        "GiB" => Tok::Size(n as u64, SizeUnit::GiB),
                        unit @ ("KB" | "kB" | "MB" | "GB" | "kb" | "mb" | "gb" | "Kb" | "Mb"
                        | "Gb") => {
                            let binary = match unit.chars().next() {
                                Some('K' | 'k') => "KiB",
                                Some('M' | 'm') => "MiB",
                                _ => "GiB",
                            };
                            return Err(Diagnostic::new(
                                start..self.pos,
                                format!(
                                    "`{unit}` means 1000 or 1024 to different readers; sizes use binary units, such as `{n}{binary}`"
                                ),
                            ));
                        }
                        unit => {
                            return Err(Diagnostic::new(
                                start..self.pos,
                                format!(
                                    "unknown unit `{unit}`; durations use `ms`, `s`, `m` or `h`, such as `10s`, and sizes `B`, `KiB`, `MiB` or `GiB`, such as `40MiB`"
                                ),
                            ));
                        }
                    };
                    self.push(tok, start);
                }
                c if c.is_ascii_alphabetic() || c == '_' => {
                    while self
                        .peek()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                    {
                        self.bump();
                    }
                    let word = self.src[start..self.pos].to_string();
                    self.push(Tok::Ident(word), start);
                }
                _ => {
                    self.bump();
                    let tok = match c {
                        '{' => Tok::LBrace,
                        '}' => Tok::RBrace,
                        '(' => Tok::LParen,
                        ')' => Tok::RParen,
                        '[' => Tok::LBracket,
                        ']' => Tok::RBracket,
                        ',' => Tok::Comma,
                        ':' => Tok::Colon,
                        '.' if self.src[self.pos..].starts_with("..") => {
                            self.bump();
                            self.bump();
                            Tok::Ellipsis
                        }
                        '.' => Tok::Dot,
                        '=' if self.peek() == Some('=') => {
                            self.bump();
                            Tok::EqEq
                        }
                        '=' => Tok::Eq,
                        '!' if self.peek() == Some('=') => {
                            self.bump();
                            Tok::Ne
                        }
                        '<' if self.peek() == Some('=') => {
                            self.bump();
                            Tok::Le
                        }
                        '<' => Tok::Lt,
                        '>' if self.peek() == Some('=') => {
                            self.bump();
                            Tok::Ge
                        }
                        '>' => Tok::Gt,
                        '+' => Tok::Plus,
                        '*' => Tok::Star,
                        '-' if self.peek() == Some('>') => {
                            self.bump();
                            Tok::Arrow
                        }
                        '-' => Tok::Minus,
                        '/' => {
                            return Err(Diagnostic::new(
                                start..self.pos,
                                "unexpected `/`: a regular expression can only follow `matching`",
                            ));
                        }
                        _ => {
                            return Err(Diagnostic::new(
                                start..self.pos,
                                format!("unexpected character `{c}`"),
                            ));
                        }
                    };
                    self.push(tok, start);
                }
            }
        }
        let end = self.src.len();
        self.tokens.push(Token {
            tok: Tok::Eof,
            span: end..end,
        });
        Ok(self.tokens)
    }

    fn regex(&mut self) -> Result<(), Diagnostic> {
        let start = self.pos;
        self.bump();
        loop {
            match self.bump() {
                Some('\\') => {
                    if matches!(self.bump(), None | Some('\n')) {
                        break;
                    }
                }
                Some('/') => {
                    let text = self.src[start + 1..self.pos - 1].to_string();
                    self.push(Tok::Regex(text), start);
                    return Ok(());
                }
                None | Some('\n') => break,
                Some(_) => {}
            }
        }
        Err(Diagnostic::new(
            start..self.pos,
            "this regular expression has no closing `/`",
        ))
    }

    /// `"""…"""`: no escapes, no interpolation, any number of lines. A first and a last line that are
    /// blank are dropped, and so is the indentation the other lines have in common.
    fn raw(&mut self) -> Result<(), Diagnostic> {
        let start = self.pos;
        let inner = start + 3;
        let Some(len) = self.src[inner..].find("\"\"\"") else {
            let end = self.src[start..]
                .find('\n')
                .map_or(self.src.len(), |i| start + i);
            return Err(Diagnostic::new(
                start..end,
                "this text has no closing `\"\"\"`",
            ));
        };
        self.pos = inner + len + 3;
        let (text, lines) = dedent(&self.src[inner..inner + len], inner);
        self.push(Tok::Raw { text, lines }, start);
        Ok(())
    }

    fn string(&mut self) -> Result<(), Diagnostic> {
        let start = self.pos;
        self.bump();
        let mut parts = Vec::new();
        let mut lit = String::new();
        loop {
            let at = self.pos;
            match self.bump() {
                Some('"') => break,
                Some('\\') => {
                    let c = match self.bump() {
                        Some('n') => '\n',
                        Some('t') => '\t',
                        Some(c @ ('\\' | '"' | '{' | '}')) => c,
                        _ => {
                            return Err(Diagnostic::new(
                                at..self.pos,
                                "unknown escape; the escapes are \\n, \\t, \\\\, \\\", \\{ and \\}",
                            ));
                        }
                    };
                    lit.push(c);
                }
                Some('{') => {
                    if !lit.is_empty() {
                        parts.push(StrTok::Lit(std::mem::take(&mut lit)));
                    }
                    let inner = self.pos;
                    self.interpolation(at)?;
                    parts.push(StrTok::Interp(inner..self.pos - 1));
                }
                None | Some('\n') => {
                    return Err(Diagnostic::new(
                        start..at,
                        "this string has no closing `\"`",
                    ));
                }
                Some(c) => lit.push(c),
            }
        }
        if !lit.is_empty() {
            parts.push(StrTok::Lit(lit));
        }
        self.push(Tok::Str(parts), start);
        Ok(())
    }
}

impl Lexer<'_> {
    /// Skips the expression inside a string's `{…}`, after the `{` at byte `at`, up to and including its
    /// closing `}`. The expression may hold objects, with braces of their own, and strings, with
    /// interpolations of their own (ADR 0031).
    fn interpolation(&mut self, at: usize) -> Result<(), Diagnostic> {
        let unclosed = |end: usize| {
            Diagnostic::new(
                at..end,
                "this `{` has no closing `}`. `{` starts an interpolation, such as `{key}`; for a literal `{`, write `\\{`",
            )
        };
        let mut depth = 0;
        loop {
            match self.bump() {
                Some('}') if depth == 0 => return Ok(()),
                Some('}') => depth -= 1,
                Some('{') => depth += 1,
                Some('"') => loop {
                    let quote = self.pos;
                    match self.bump() {
                        Some('"') => break,
                        Some('\\') => {
                            self.bump();
                        }
                        Some('{') => self.interpolation(quote)?,
                        None | Some('\n') => return Err(unclosed(self.pos)),
                        Some(_) => {}
                    }
                },
                None | Some('\n') => return Err(unclosed(self.pos)),
                Some(_) => {}
            }
        }
    }
}

/// The text of `"""…"""` whose contents start at byte `at` of the source, and where each of its lines
/// starts there.
fn dedent(content: &str, at: usize) -> (String, Vec<usize>) {
    let mut lines: Vec<(usize, &str)> = Vec::new();
    let mut offset = at;
    for line in content.split_inclusive('\n') {
        lines.push((offset, line.strip_suffix('\n').unwrap_or(line)));
        offset += line.len();
    }
    if content.ends_with('\n') {
        lines.push((offset, ""));
    }
    let blank = |l: &str| l.trim().is_empty();
    if lines.len() > 1 {
        if lines.first().is_some_and(|(_, l)| blank(l)) {
            lines.remove(0);
        }
        if lines.last().is_some_and(|(_, l)| blank(l)) {
            lines.pop();
        }
    }
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let common = lines
        .iter()
        .filter(|(_, l)| !blank(l))
        .map(|(_, l)| indent(l))
        .min()
        .unwrap_or(0);
    let mut text = Vec::new();
    let mut starts = Vec::new();
    for (offset, line) in lines {
        let cut = common.min(line.len());
        text.push(&line[cut..]);
        starts.push(offset + cut);
    }
    (text.join("\n"), starts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        lex(src).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn strings_split_into_parts() {
        let src = r#""/kv/{key}\{""#;
        let t = toks(src);
        let Tok::Str(parts) = &t[0] else { panic!() };
        assert_eq!(parts[0], StrTok::Lit("/kv/".into()));
        let StrTok::Interp(span) = &parts[1] else {
            panic!()
        };
        assert_eq!(&src[span.clone()], "key");
        assert_eq!(parts[2], StrTok::Lit("{".into()));
    }

    #[test]
    fn raw_text_loses_its_common_indentation() {
        let src = "x = \"\"\"\n    query {\n      a\n    }\n  \"\"\" y";
        let t = lex(src).unwrap();
        let Tok::Raw { text, lines } = &t[2].tok else {
            panic!("{t:?}")
        };
        assert_eq!(text, "query {\n  a\n}");
        assert!(src[lines[1]..].starts_with("  a\n"));
        assert_eq!(t[3].tok, Tok::Ident("y".into()));
        let Tok::Raw { text, .. } = &toks(r#""""{"a": "b"}""""#)[0] else {
            panic!()
        };
        assert_eq!(text, r#"{"a": "b"}"#);
        assert!(lex("x = \"\"\"never closed").is_err());
    }

    #[test]
    fn regex_only_after_matching() {
        assert_eq!(
            toks("text matching /a\\/b/"),
            [
                Tok::Ident("text".into()),
                Tok::Ident("matching".into()),
                Tok::Regex("a\\/b".into()),
                Tok::Eof
            ]
        );
        assert!(lex("x / y").is_err());
    }

    #[test]
    fn trailing_comments_are_rejected() {
        let e = lex("state x = 1 // no").unwrap_err();
        assert_eq!(e.message, "a comment must be on a line of its own");
    }

    #[test]
    fn durations() {
        assert_eq!(
            toks("10s 500ms 2m 24h 3"),
            [
                Tok::Duration(10, DurationUnit::S),
                Tok::Duration(500, DurationUnit::Ms),
                Tok::Duration(2, DurationUnit::M),
                Tok::Duration(24, DurationUnit::H),
                Tok::Num(3),
                Tok::Eof
            ]
        );
        assert!(lex("10d").is_err());
    }

    #[test]
    fn sizes() {
        assert_eq!(
            toks("40MiB 512B 2GiB 4KiB"),
            [
                Tok::Size(40, SizeUnit::MiB),
                Tok::Size(512, SizeUnit::B),
                Tok::Size(2, SizeUnit::GiB),
                Tok::Size(4, SizeUnit::KiB),
                Tok::Eof
            ]
        );
        let e = lex("40MB").unwrap_err();
        assert!(e.message.contains("`40MiB`"), "{}", e.message);
        assert!(lex("40mib").is_err());
    }

    #[test]
    fn operators() {
        assert_eq!(
            toks("= == != ->"),
            [Tok::Eq, Tok::EqEq, Tok::Ne, Tok::Arrow, Tok::Eof]
        );
        assert_eq!(
            toks("< <= > >= + - -1 : ... *"),
            [
                Tok::Lt,
                Tok::Le,
                Tok::Gt,
                Tok::Ge,
                Tok::Plus,
                Tok::Minus,
                Tok::Minus,
                Tok::Num(1),
                Tok::Colon,
                Tok::Ellipsis,
                Tok::Star,
                Tok::Eof
            ]
        );
    }
}
