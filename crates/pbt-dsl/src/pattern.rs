//! Generating text that matches a regular expression, for `text matching /…/`.
//!
//! Supports the subset specifications need: literals, escapes (`\d`, `\w`, `\s`, `\n`, `\r`, `\t` and
//! escaped punctuation), classes with ranges, negated classes, `.`, `*`, `+`, `?`, `{m}`, `{m,}`, `{m,n}`,
//! groups and `|`. A negated class draws from the characters `text` draws, without those it excludes. `^` at the start and `$`
//! at the end are allowed and change nothing, because the whole text always matches.
//!
//! Simpler values come first (ADR 0008): the first character of a class as written, the first alternative
//! of `|`, and the fewest repetitions.

use pbt_runtime::Choices;
use pbt_runtime::generate::{list, pick};

use crate::random::TEXT_ALPHABET;

/// How many repetitions `*`, `+` and `{m,}` allow beyond their minimum.
const UNBOUNDED_EXTRA: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// One character from the list, simplest first.
    Chars(Vec<char>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, usize, usize),
}

/// An error at a byte offset of the pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub at: usize,
    pub len: usize,
    pub message: String,
}

pub fn parse(src: &str) -> Result<Node, Error> {
    let mut p = Parser {
        chars: src.char_indices().collect(),
        pos: 0,
        len: src.len(),
    };
    if p.peek() == Some('^') {
        p.pos += 1;
    }
    let node = p.alt()?;
    if p.peek() == Some('$') && p.pos + 1 == p.chars.len() {
        p.pos += 1;
    }
    if let Some(c) = p.peek() {
        return Err(p.error(&format!("unexpected `{c}` in the regular expression")));
    }
    Ok(node)
}

pub fn generate(node: &Node, c: &mut Choices, out: &mut String) {
    match node {
        Node::Chars(chars) => out.push(if chars.len() == 1 {
            chars[0]
        } else {
            *pick(c, chars)
        }),
        Node::Concat(nodes) => {
            for n in nodes {
                generate(n, c, out);
            }
        }
        Node::Alt(nodes) => generate(pick(c, nodes), c, out),
        Node::Repeat(node, min, max) => {
            for s in list(c, *min, *max, 3, |c| {
                let mut s = String::new();
                generate(node, c, &mut s);
                s
            }) {
                out.push_str(&s);
            }
        }
    }
}

struct Parser {
    chars: Vec<(usize, char)>,
    pos: usize,
    len: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).map(|&(_, c)| c)
    }

    fn offset(&self) -> usize {
        self.chars.get(self.pos).map_or(self.len, |&(i, _)| i)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn error(&self, message: &str) -> Error {
        Error {
            at: self.offset(),
            len: self.peek().map_or(0, char::len_utf8),
            message: message.into(),
        }
    }

    fn alt(&mut self) -> Result<Node, Error> {
        let mut options = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.bump();
            options.push(self.concat()?);
        }
        Ok(if options.len() == 1 {
            options.pop().expect("one option")
        } else {
            Node::Alt(options)
        })
    }

    fn concat(&mut self) -> Result<Node, Error> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' || (c == '$' && self.pos + 1 == self.chars.len()) {
                break;
            }
            let atom = self.atom()?;
            nodes.push(self.quantified(atom)?);
        }
        Ok(if nodes.len() == 1 {
            nodes.pop().expect("one node")
        } else {
            Node::Concat(nodes)
        })
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, Error> {
        let (min, max) = match self.peek() {
            Some('*') => (0, UNBOUNDED_EXTRA),
            Some('+') => (1, 1 + UNBOUNDED_EXTRA),
            Some('?') => (0, 1),
            Some('{') => return self.braces(atom),
            _ => return Ok(atom),
        };
        self.bump();
        self.no_lazy()?;
        Ok(Node::Repeat(Box::new(atom), min, max))
    }

    fn no_lazy(&self) -> Result<(), Error> {
        match self.peek() {
            Some('?' | '+') => Err(self.error("lazy and possessive quantifiers are not supported")),
            Some('*' | '{') => Err(self.error("a quantifier cannot follow another quantifier")),
            _ => Ok(()),
        }
    }

    fn braces(&mut self, atom: Node) -> Result<Node, Error> {
        let start = self.pos;
        self.bump();
        let number = |p: &mut Parser| -> Option<usize> {
            let mut s = String::new();
            while let Some(c) = p.peek().filter(char::is_ascii_digit) {
                s.push(c);
                p.bump();
            }
            s.parse().ok()
        };
        let min = number(self);
        let (min, max) = match (min, self.peek()) {
            (Some(m), Some('}')) => (m, m),
            (Some(m), Some(',')) => {
                self.bump();
                match number(self) {
                    Some(n) => (m, n),
                    None => (m, m + UNBOUNDED_EXTRA),
                }
            }
            _ => {
                self.pos = start;
                return Err(self.error("expected a repetition such as `{3}`, `{1,64}` or `{2,}`"));
            }
        };
        if self.bump() != Some('}') {
            self.pos = start;
            return Err(self.error("this repetition has no closing `}`"));
        }
        if max < min {
            self.pos = start;
            return Err(self.error(&format!(
                "`{{{min},{max}}}` allows no repetitions: {max} is less than {min}"
            )));
        }
        self.no_lazy()?;
        Ok(Node::Repeat(Box::new(atom), min, max))
    }

    fn atom(&mut self) -> Result<Node, Error> {
        let c = self.peek().expect("atom has a character");
        match c {
            '(' => {
                self.bump();
                if self.peek() == Some('?') {
                    self.bump();
                    if self.bump() != Some(':') {
                        self.pos -= 1;
                        return Err(self.error("only `(…)` and `(?:…)` groups are supported"));
                    }
                }
                let inner = self.alt()?;
                if self.bump() != Some(')') {
                    return Err(self.error("this group has no closing `)`"));
                }
                Ok(inner)
            }
            '[' => self.class(),
            '.' => {
                self.bump();
                Ok(Node::Chars(TEXT_ALPHABET.to_vec()))
            }
            '\\' => {
                self.bump();
                Ok(Node::Chars(self.escape()?))
            }
            '*' | '+' | '?' | '{' => Err(self.error(&format!("`{c}` has nothing to repeat"))),
            '^' | '$' => Err(self.error(&format!(
                "`{c}` is only allowed at the start (`^`) or end (`$`); the whole text always matches"
            ))),
            _ => {
                self.bump();
                Ok(Node::Chars(vec![c]))
            }
        }
    }

    fn escape(&mut self) -> Result<Vec<char>, Error> {
        let Some(c) = self.peek() else {
            return Err(self.error("the pattern ends with `\\`"));
        };
        let chars = match c {
            'd' => ('0'..='9').collect(),
            'w' => ('a'..='z')
                .chain('A'..='Z')
                .chain('0'..='9')
                .chain(['_'])
                .collect(),
            's' => vec![' ', '\t', '\n'],
            'n' => vec!['\n'],
            'r' => vec!['\r'],
            't' => vec!['\t'],
            c if c.is_ascii_punctuation() => vec![c],
            _ => return Err(self.error(&format!("`\\{c}` is not supported"))),
        };
        self.bump();
        Ok(chars)
    }

    fn class(&mut self) -> Result<Node, Error> {
        let start = self.pos;
        self.bump();
        let negated = self.peek() == Some('^');
        if negated {
            self.bump();
        }
        let mut chars: Vec<char> = Vec::new();
        let mut first = true;
        loop {
            let c = match self.bump() {
                None => {
                    self.pos = start;
                    return Err(self.error("this class has no closing `]`"));
                }
                Some(']') if !first => break,
                Some('\\') => {
                    for c in self.escape()? {
                        if !chars.contains(&c) {
                            chars.push(c);
                        }
                    }
                    first = false;
                    continue;
                }
                Some(c) => c,
            };
            first = false;
            if self.peek() == Some('-')
                && self.chars.get(self.pos + 1).is_some_and(|&(_, n)| n != ']')
            {
                self.bump();
                let end = self.bump().expect("checked above");
                if end < c {
                    self.pos -= 3;
                    return Err(self.error(&format!("the range `{c}-{end}` is backwards")));
                }
                for x in c..=end {
                    if !chars.contains(&x) {
                        chars.push(x);
                    }
                }
            } else if !chars.contains(&c) {
                chars.push(c);
            }
        }
        if negated {
            let rest: Vec<char> = TEXT_ALPHABET
                .iter()
                .copied()
                .filter(|c| !chars.contains(c))
                .collect();
            if rest.is_empty() {
                self.pos = start;
                return Err(self.error("this class excludes every character"));
            }
            return Ok(Node::Chars(rest));
        }
        Ok(Node::Chars(chars))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_keep_the_written_order() {
        assert_eq!(
            parse("[b-a]").unwrap_err().message,
            "the range `b-a` is backwards"
        );
        let Node::Repeat(class, 1, 64) = parse("[A-C_-]{1,64}").unwrap() else {
            panic!()
        };
        assert_eq!(*class, Node::Chars(vec!['A', 'B', 'C', '_', '-']));
    }

    #[test]
    fn simplest_choice_is_the_shortest_match_of_the_first_options() {
        let node = parse("^(ab|c)[x-z]{2,5}$").unwrap();
        let mut c = Choices::replay(&[]);
        let mut s = String::new();
        generate(&node, &mut c, &mut s);
        assert_eq!(s, "abxx");
    }

    #[test]
    fn negated_classes_draw_the_other_characters() {
        let Node::Chars(chars) = parse(r"[^@ \t\r\n0-8]").unwrap() else {
            panic!()
        };
        assert_eq!(chars[0], '9');
        assert!(!chars.contains(&'@') && !chars.contains(&' '));
    }

    #[test]
    fn unsupported_syntax_is_reported_where_it_is() {
        assert_eq!(parse("a+?").unwrap_err().at, 2);
        assert_eq!(parse("a^").unwrap_err().at, 1);
    }

    proptest::proptest! {
        #[test]
        fn generated_text_matches_the_pattern(choices in proptest::collection::vec(proptest::num::u64::ANY, 0..200)) {
            for re in ["[A-Za-z0-9_-]{1,64}", "(ab|c)+x?", r"\d{3}-\w*", "^a.b$", "[a-c]{2,}", r"\[[\]x-]\]", r"[^@ \t\r\n]{1,64}@[^@]{1,35}"] {
                let node = parse(re).unwrap();
                let mut c = Choices::replay(&choices);
                let mut s = String::new();
                generate(&node, &mut c, &mut s);
                let full = regex::Regex::new(&format!("^(?:{re})$")).unwrap();
                proptest::prop_assert!(full.is_match(&s), "{:?} does not match /{}/", s, re);
            }
        }
    }
}
