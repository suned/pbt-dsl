//! Errors in a specification, and how they are shown: `file:line:col: error: message`, then the line and a
//! caret under the offending part. Deliberately plain until error messages get their own decision.

use crate::syntax::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Diagnostic {
            span,
            message: message.into(),
        }
    }
}

/// The 1-based line and column (in characters) of byte offset `at`.
pub fn line_col(src: &str, at: usize) -> (usize, usize) {
    let at = at.min(src.len());
    let before = &src[..at];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, src[start..at].chars().count() + 1)
}

/// Renders `diagnostics` against the source they were found in.
pub fn render(file: &str, src: &str, diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    for d in diagnostics {
        let (line, col) = line_col(src, d.span.start);
        let start = src[..d.span.start.min(src.len())]
            .rfind('\n')
            .map_or(0, |i| i + 1);
        let end = src[start..].find('\n').map_or(src.len(), |i| start + i);
        let text = &src[start..end];
        let width = src[d.span.start.min(end)..d.span.end.clamp(d.span.start, end)]
            .chars()
            .count()
            .max(1);
        let gutter = line.to_string().len();
        out.push_str(&format!("{file}:{line}:{col}: error: {}\n", d.message));
        out.push_str(&format!("{:gutter$} |\n", ""));
        out.push_str(&format!("{line} | {text}\n"));
        out.push_str(&format!(
            "{:gutter$} | {}{}\n",
            "",
            " ".repeat(col - 1),
            "^".repeat(width)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_at_the_span() {
        let src = "state store = empty map\nrandom keys = earlier kes\n";
        let at = src.find("kes").unwrap();
        let out = render(
            "x.pbt",
            src,
            &[Diagnostic::new(at..at + 3, "`kes` is not defined")],
        );
        assert_eq!(
            out,
            "x.pbt:2:23: error: `kes` is not defined\n  |\n2 | random keys = earlier kes\n  |                       ^^^\n"
        );
    }
}
