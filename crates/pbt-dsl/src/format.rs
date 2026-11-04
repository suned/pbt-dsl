//! The canonical layout (ADR 0012): two-space indentation, a blank line between declarations (consecutive
//! `state` lines and consecutive `random` lines stay together, unless the author separated them with a
//! blank line), one rule per line with the `->` of an
//! action's rules aligned, and comments kept on their own lines.

use crate::syntax::*;

/// Lays out `f`, which was parsed from `src`.
pub fn file(f: &File, src: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<&Item> = None;
    for item in &f.items {
        if let Some(p) = prev {
            let grouped = item.comments.is_empty()
                && matches!(
                    (&p.kind, &item.kind),
                    (ItemKind::State { .. }, ItemKind::State { .. })
                        | (ItemKind::Random { .. }, ItemKind::Random { .. })
                )
                && !src[p.span.end..item.span.start].contains("\n\n");
            if !grouped {
                out.push('\n');
            }
        }
        comments(&mut out, &item.comments, "");
        self::item(&mut out, &item.kind);
        prev = Some(item);
    }
    if !f.trailing.is_empty() {
        if prev.is_some() {
            out.push('\n');
        }
        comments(&mut out, &f.trailing, "");
    }
    out
}

fn comments(out: &mut String, comments: &[String], indent: &str) {
    for c in comments {
        out.push_str(indent);
        out.push_str("//");
        out.push_str(c);
        out.push('\n');
    }
}

fn item(out: &mut String, kind: &ItemKind) {
    match kind {
        ItemKind::Service {
            name,
            entries,
            trailing,
        } => {
            out.push_str(&format!("service {} {{\n", name.name));
            // A fixed order, so that every service block reads the same way. Comments move with their entry.
            let mut entries: Vec<&ServiceEntry> = entries.iter().collect();
            entries.sort_by_key(|e| ENTRY_ORDER.iter().position(|w| *w == e.kind.word()));
            for e in entries {
                comments(out, &e.comments, "  ");
                let line = match &e.kind {
                    EntryKind::Image(v)
                    | EntryKind::Workdir(v)
                    | EntryKind::Command(v)
                    | EntryKind::ReadyTimeout(v)
                    | EntryKind::MemoryLimit(v) => format!("{} = {}", e.kind.word(), expr(v)),
                    EntryKind::Layer { dir, at } => format!("layer {} at {}", expr(dir), expr(at)),
                    EntryKind::Env { name, value } => {
                        format!("env {} = {}", name.name, expr(value))
                    }
                    EntryKind::Port { name, number } => {
                        format!("port {} = {}", name.name, expr(number))
                    }
                };
                out.push_str(&format!("  {line}\n"));
            }
            comments(out, trailing, "  ");
            out.push_str("}\n");
        }
        ItemKind::Protocol {
            name,
            settings,
            trailing,
        } => {
            out.push_str(&format!("protocol {} {{\n", name.name));
            for setting in settings {
                comments(out, &setting.comments, "  ");
                out.push_str(&format!(
                    "  {} = {}\n",
                    setting.name.name,
                    text_value(&setting.value, 2)
                ));
            }
            comments(out, trailing, "  ");
            out.push_str("}\n");
        }
        ItemKind::Dependency(d) => {
            out.push_str(&format!("dependency {} {{\n", d.name.name));
            out.push_str(&format!(
                "  imitate {} on {}\n",
                d.imitation.name,
                expr(&d.at)
            ));
            for (i, entry) in d.entries.iter().enumerate() {
                match entry {
                    DependencyEntry::Setting(setting) => {
                        comments(out, &setting.comments, "  ");
                        out.push_str(&format!(
                            "  {} = {}\n",
                            setting.name.name,
                            expr(&setting.value)
                        ));
                    }
                    DependencyEntry::Resource(r) => {
                        // A resource block is set apart from what comes before it by a blank line.
                        let _ = i;
                        out.push('\n');
                        comments(out, &r.comments, "  ");
                        out.push_str(&format!("  {} {} {{\n", r.kind.name, r.name.name));
                        for setting in &r.settings {
                            comments(out, &setting.comments, "    ");
                            out.push_str(&format!(
                                "    {} = {}\n",
                                setting.name.name,
                                expr(&setting.value)
                            ));
                        }
                        comments(out, &r.trailing, "    ");
                        out.push_str("  }\n");
                    }
                }
            }
            comments(out, &d.trailing, "  ");
            out.push_str("}\n");
        }
        ItemKind::State { name, init } => {
            out.push_str(&format!("state {} = {}\n", name.name, expr(init)));
        }
        ItemKind::Random { name, sources } => {
            out.push_str(&random(&format!("random {} = ", name.name), sources));
            out.push('\n');
        }
        ItemKind::Expect(e) => {
            out.push_str(&expectation("expect ", e, 0));
            out.push('\n');
        }
        ItemKind::Action { name, params, body } => {
            let params: Vec<String> = params
                .iter()
                .map(|p| format!("{} from {}", p.name.name, alternatives(&p.from)))
                .collect();
            out.push_str(&format!("action {}({}) {{\n", name.name, params.join(", ")));
            block(out, body);
        }
        ItemKind::Invariant {
            name,
            conditions,
            trailing,
        } => {
            out.push_str(&format!("invariant {} {{\n", name.name));
            for c in conditions {
                comments(out, &c.comments, "  ");
                out.push_str(&format!("  {}\n", expr(&c.expr)));
            }
            comments(out, trailing, "  ");
            out.push_str("}\n");
        }
    }
}

const ENTRY_ORDER: &[&str] = &[
    "image",
    "layer",
    "workdir",
    "command",
    "env",
    "port",
    "ready_timeout",
    "memory_limit",
];

/// Generators separated by `or`, on one line.
fn alternatives(sources: &[Source]) -> String {
    sources.iter().map(source).collect::<Vec<_>>().join(" or ")
}

fn source(s: &Source) -> String {
    match &s.kind {
        SourceKind::Earlier(name) => format!("earlier {}", name.name),
        SourceKind::Text => "text".into(),
        SourceKind::Matching(re, _) => format!("text matching /{re}/"),
        SourceKind::TextLength(lo, hi) => format!("text with length between {lo} and {hi}"),
        SourceKind::Integer(lo, hi) => format!("integer between {lo} and {hi}"),
        SourceKind::Duration((lo, lu), (hi, hu)) => format!(
            "duration between {lo}{} and {hi}{}",
            lu.as_str(),
            hu.as_str()
        ),
        SourceKind::OneOf(name) => format!("one of {}", name.name),
        SourceKind::Literal(e) => expr(e),
        SourceKind::Absent => "absent".into(),
        SourceKind::Ref(name) => name.name.clone(),
        SourceKind::Invalid(name) => format!("invalid {}", name.name),
        SourceKind::Object { spread, fields } => {
            let mut parts: Vec<String> = spread.iter().map(|n| format!("...{}", n.name)).collect();
            parts.extend(
                fields
                    .iter()
                    .map(|f| format!("{}: {}", json_key(&f.key), alternatives(&f.alts))),
            );
            format!("{{{}}}", parts.join(", "))
        }
        SourceKind::List {
            element,
            unique,
            lo,
            hi,
        } => {
            let unique = match unique {
                None => String::new(),
                Some(Unique::Whole) => " unique".into(),
                Some(Unique::By(f)) => format!(" unique by {}", json_key(f)),
            };
            format!(
                "list of {}{unique} with length between {lo} and {hi}",
                source(element)
            )
        }
    }
}

/// A `random` definition after `prefix`. When it is too long, each alternative after the first goes on a
/// line of its own, starting with `or`, and an object that is still too long puts one field on each line.
fn random(prefix: &str, sources: &[Source]) -> String {
    let one = format!("{prefix}{}", alternatives(sources));
    if fits(0, &one) {
        return one;
    }
    let mut out = String::new();
    for (i, s) in sources.iter().enumerate() {
        let (lead, indent) = if i == 0 {
            (prefix.to_string(), 0)
        } else {
            ("\n  or ".to_string(), 2)
        };
        let line = format!("{lead}{}", source(s));
        if fits(indent, line.trim_start_matches('\n')) {
            out.push_str(&line);
        } else {
            out.push_str(&lead);
            out.push_str(&broken_source(s, indent));
        }
    }
    out
}

/// An object generator with one field per line, the closing brace at `indent`; any other generator on one
/// line.
fn broken_source(s: &Source, indent: usize) -> String {
    let SourceKind::Object { spread, fields } = &s.kind else {
        return source(s);
    };
    let pad = " ".repeat(indent + 2);
    let mut out = String::from("{\n");
    if let Some(n) = spread {
        out.push_str(&format!("{pad}...{},\n", n.name));
    }
    for f in fields {
        let head = format!("{pad}{}: ", json_key(&f.key));
        let line = format!("{head}{},", alternatives(&f.alts));
        if fits(0, &line) || f.alts.len() != 1 {
            out.push_str(&line);
        } else {
            out.push_str(&head);
            out.push_str(&broken_source(&f.alts[0], indent + 2));
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str(&" ".repeat(indent));
    out.push('}');
    out
}

/// The longest line the formatter writes before it breaks a line (ADR 0015).
const WIDTH: usize = 100;

fn block(out: &mut String, b: &Block) {
    statements(out, b, 2);
    out.push_str("}\n");
}

/// The statements of a block, each indented by `indent` spaces, and the block's trailing comments.
fn statements(out: &mut String, b: &Block, indent: usize) {
    let pad = " ".repeat(indent);
    // The width of the longest rule head (`when …` or `otherwise`) in each run of consecutive rules.
    let head = |s: &Stmt| match &s.kind {
        StmtKind::When(cond, _) => Some(format!("when {}", expr(cond))),
        StmtKind::Otherwise(_) => Some("otherwise".to_string()),
        _ => None,
    };
    let mut widths = vec![0; b.stmts.len()];
    let mut i = 0;
    while i < b.stmts.len() {
        let mut j = i;
        while j < b.stmts.len() && head(&b.stmts[j]).is_some() {
            j += 1;
        }
        let width = (i..j)
            .map(|k| head(&b.stmts[k]).map_or(0, |h| h.chars().count()))
            .max()
            .unwrap_or(0);
        // The `->` are aligned only while every rule written on one line still fits, broken as it may be.
        let fits_aligned = (i..j).all(|k| match &b.stmts[k].kind {
            StmtKind::When(_, Outcome::Line(e)) | StmtKind::Otherwise(Outcome::Line(e)) => {
                expectation(&format!("{:width$} -> expect ", ""), e, indent)
                    .lines()
                    .all(|l| fits(indent, l))
            }
            _ => true,
        });
        for (k, w) in widths[i..j].iter_mut().enumerate() {
            *w = if fits_aligned {
                width
            } else {
                head(&b.stmts[i + k]).map_or(0, |h| h.chars().count())
            };
        }
        i = j.max(i + 1);
    }

    for (stmt, width) in b.stmts.iter().zip(widths) {
        comments(out, &stmt.comments, &pad);
        out.push_str(&pad);
        match &stmt.kind {
            StmtKind::Request(r) => out.push_str(&request(r, indent)),
            StmtKind::Close(h) => out.push_str(&format!("do close {}", expr(h))),
            StmtKind::Advance(d) => out.push_str(&format!("do clock advance {}", expr(d))),
            StmtKind::Operation(op) => out.push_str(&operation("do ", op, indent)),
            StmtKind::Expect(e) => out.push_str(&expectation("expect ", e, indent)),
            StmtKind::Effect(e) => out.push_str(&effect(e, indent)),
            StmtKind::When(_, outcome) | StmtKind::Otherwise(outcome) => {
                let h = head(stmt).expect("a rule");
                let h = format!("{h:width$} -> ");
                match outcome {
                    Outcome::Line(e) => {
                        out.push_str(&expectation(&format!("{h}expect "), e, indent))
                    }
                    Outcome::Block(inner) => {
                        out.push_str(&format!("{h}{{\n"));
                        statements(out, inner, indent + 2);
                        out.push_str(&pad);
                        out.push('}');
                    }
                }
            }
            StmtKind::Afterwards(Post::Becomes(t, v)) => out.push_str(&becomes(t, v, None, indent)),
            StmtKind::Afterwards(Post::BecomesEach(t, v, each)) => {
                out.push_str(&becomes(t, v, Some(each), indent))
            }
            StmtKind::Afterwards(Post::Fact(e)) => out.push_str(&format!("afterwards {}", expr(e))),
        }
        out.push('\n');
    }
    comments(out, &b.trailing, &pad);
}

/// `afterwards <target> becomes <value> [for each …]`. When it is too long, the value's object or list
/// breaks into one element per line, then `for each` goes on a line of its own.
fn becomes(t: &Expr, v: &Expr, each: Option<&Each>, indent: usize) -> String {
    let head = format!("afterwards {} becomes ", expr(t));
    let clause = each.map(each_clause);
    let line = |value: String| match &clause {
        Some(c) => format!("{head}{value} {c}"),
        None => format!("{head}{value}"),
    };
    let one = line(expr(v));
    if fits(indent, &one) {
        return one;
    }
    if let Some(c) = &clause {
        let main = format!("{head}{}", expr(v));
        if fits(indent, &main) {
            return format!("{main}\n{}{c}", " ".repeat(indent + 2));
        }
    }
    if matches!(v.kind, ExprKind::Object { .. } | ExprKind::Each(_)) {
        return line(broken(v, indent));
    }
    one
}

/// `for each <name> in <collection> [where <condition>]`.
fn each_clause(each: &Each) -> String {
    let mut clause = format!(
        "for each {} in {}",
        each.name.name,
        prec_expr(&each.collection, POSTFIX)
    );
    if let Some(f) = &each.filter {
        clause.push_str(&format!(" where {}", prec_expr(f, 1)));
    }
    clause
}

/// An operation of a dependency after `prefix` (ADR 0038). When it is too long, the last field's object
/// breaks into one field per line, then every field's.
fn operation(prefix: &str, op: &Operation, indent: usize) -> String {
    let mut line = format!("{prefix}{} {}", op.dependency.name, op.name.name);
    for h in &op.head {
        line.push(' ');
        line.push_str(&prec_expr(h, 1));
    }
    if let Some(r) = &op.resource {
        line.push_str(&format!(" on {}", r.name));
    }
    if op.with.is_empty() {
        return line;
    }
    let with = |broken_from: usize| {
        let fields: Vec<String> = op
            .with
            .iter()
            .enumerate()
            .map(|(i, (name, value))| {
                let v = if i >= broken_from && matches!(value.kind, ExprKind::Object { .. }) {
                    broken(value, indent)
                } else {
                    prec_expr(value, 1)
                };
                format!("{} {v}", name.name)
            })
            .collect();
        format!("{line} with {}", fields.join(", "))
    };
    let one = with(op.with.len());
    if fits(indent, &one) {
        return one;
    }
    let last = with(op.with.len() - 1);
    if fits(indent, last.rsplit('\n').next().unwrap_or(&last)) {
        last
    } else {
        with(0)
    }
}

/// A request line (ADR 0032). When it is too long, the last field's object breaks into one field per line,
/// then every field's.
fn request(r: &Request, indent: usize) -> String {
    let head: Vec<String> = r
        .head
        .iter()
        .map(|h| match h {
            HeadArg::Word(w) => w.name.clone(),
            HeadArg::Expr(e) => text_value(e, indent),
        })
        .collect();
    let line = format!(
        "do {} {} on {}",
        r.protocol.name,
        head.join(" "),
        r.port.name
    );
    if r.with.is_empty() {
        return line;
    }
    let with = |broken_from: usize| {
        let fields: Vec<String> = r
            .with
            .iter()
            .enumerate()
            .map(|(i, (name, value))| {
                let v = if i >= broken_from && matches!(value.kind, ExprKind::Object { .. }) {
                    broken(value, indent)
                } else {
                    text_value(value, indent)
                };
                format!("{} {v}", name.name)
            })
            .collect();
        format!("{line} with {}", fields.join(", "))
    };
    // A line after a `"""…"""` block starts at `indent`, so only the last line is measured.
    let fits_last = |s: &str| match s.rsplit_once('\n') {
        Some((_, last)) => fits(0, last),
        None => fits(indent, s),
    };
    let one = with(r.with.len());
    if fits_last(&one) {
        return one;
    }
    let last = with(r.with.len() - 1);
    if fits_last(&last) { last } else { with(0) }
}

/// A value, with `"""…"""` text that spans lines laid out as a block: its lines indented one level more
/// than `indent`, and its closing quotes at `indent`.
fn text_value(e: &Expr, indent: usize) -> String {
    match &e.kind {
        ExprKind::Raw { text, .. } => raw(text, indent),
        _ => expr(e),
    }
}

fn raw(text: &str, indent: usize) -> String {
    if !text.contains('\n') {
        return format!("\"\"\"{text}\"\"\"");
    }
    let pad = " ".repeat(indent + 2);
    let mut s = String::from("\"\"\"\n");
    for line in text.lines() {
        if !line.is_empty() {
            s.push_str(&pad);
            s.push_str(line);
        }
        s.push('\n');
    }
    s.push_str(&" ".repeat(indent));
    s.push_str("\"\"\"");
    s
}

/// Whether `line`, indented by `indent` spaces, fits within the width.
fn fits(indent: usize, line: &str) -> bool {
    indent + line.chars().count() <= WIDTH
}

/// An `expect` line after `prefix`. When it is too long, `where` moves to a line of its own, then `within`,
/// then the body's object breaks into one field per line.
fn expectation(prefix: &str, e: &Expect, indent: usize) -> String {
    let fields_line = |broken_body: bool| {
        let fields = e
            .fields
            .iter()
            .map(|(name, value)| {
                // A field's `for each` stays in parentheses, so that it is not read as the line's.
                let v = if broken_body && matches!(value.kind, ExprKind::Object { .. }) {
                    broken(value, indent)
                } else {
                    prec_expr(value, 1)
                };
                format!("{} {v}", name.name)
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{prefix}{fields}")
    };
    // `expect within 50ms`, with no other field, has no comma before `within`.
    let sep = if e.fields.is_empty() { "" } else { ", " };
    lay_out(
        &|broken| fields_line(broken).trim_end().to_string(),
        sep,
        e.within.as_ref(),
        e.where_.as_ref(),
        indent,
    )
}

/// A line made of `main` (laid out with its JSON values on one line, or broken over several), then
/// `within <duration>` after `sep` and ` where <condition>`, each optional. When it is too long, `where`
/// moves to a line of its own, then `within`, and only then does `main` break.
fn lay_out(
    main: &dyn Fn(bool) -> String,
    sep: &str,
    within: Option<&Expr>,
    where_: Option<&Expr>,
    indent: usize,
) -> String {
    let next = |s: &str| format!("\n{}{s}", " ".repeat(indent + 2));
    let within = within.map(|d| format!("within {}", expr(d)));
    let with_within = |m: String| match &within {
        Some(w) if sep.is_empty() => format!("{m} {w}"),
        Some(w) => format!("{m}{sep}{w}"),
        None => m,
    };
    let with_where = |m: String, apart: bool| match where_ {
        Some(w) if apart => format!("{m}{}", next(&where_clause(w, indent + 2))),
        Some(w) => format!("{m} where {}", expr(w)),
        None => m,
    };
    let one = with_where(with_within(main(false)), false);
    if fits(indent, &one) {
        return one;
    }
    let line = with_within(main(false));
    if fits(indent, &line) {
        return with_where(line, true);
    }
    if let Some(w) = &within
        && !sep.is_empty()
        && fits(indent, &format!("{},", main(false)))
    {
        return with_where(format!("{},{}", main(false), next(w)), true);
    }
    with_where(with_within(main(true)), true)
}

/// `where <condition>` on a line of its own at `indent`. When it is too long, each condition joined by `and`
/// goes on a line of its own, starting with `and`.
fn where_clause(w: &Expr, indent: usize) -> String {
    let one = format!("where {}", expr(w));
    if fits(indent, &one) {
        return one;
    }
    fn conjuncts<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
        match &e.kind {
            ExprKind::Binary(BinOp::And, l, r) => {
                conjuncts(l, out);
                out.push(r);
            }
            _ => out.push(e),
        }
    }
    let mut parts = Vec::new();
    conjuncts(w, &mut parts);
    if parts.len() == 1 {
        return one;
    }
    let pad = " ".repeat(indent + 2);
    let lines: Vec<String> = parts
        .iter()
        .map(|c| prec_expr(c, BinOp::And.precedence() + 1))
        .collect();
    format!("where {}", lines.join(&format!("\n{pad}and ")))
}

/// An effect line (ADR 0021). When it is too long, `where` moves to a line of its own, then `within`, then a
/// JSON value breaks into one field per line.
fn effect(e: &Effect, indent: usize) -> String {
    let line = |broken_value: bool| {
        let value = |v: &Expr| {
            if broken_value && matches!(v.kind, ExprKind::Object { .. }) {
                broken(v, indent)
            } else {
                expr(v)
            }
        };
        match &e.kind {
            EffectKind::File {
                change,
                path,
                contents,
            } => {
                let mut s = format!("expect file {} at {}", change.as_str(), expr(path));
                if let Some(c) = contents {
                    s.push_str(&format!(", contents {}", value(c)));
                }
                s
            }
            EffectKind::Http {
                method,
                path,
                destination,
                body,
            } => {
                let mut s = format!(
                    "expect http {} {} on {}",
                    method.name,
                    expr(path),
                    expr(destination)
                );
                if let Some(b) = body {
                    s.push_str(&format!(" with body {}", value(b)));
                }
                s
            }
            EffectKind::Connection {
                destination,
                contents,
            } => {
                let mut s = format!("expect connection on {}", expr(destination));
                if let Some(c) = contents {
                    s.push_str(&format!(", contents {}", value(c)));
                }
                s
            }
            EffectKind::Dependency(op) => operation("expect ", op, indent),
            EffectKind::Event { handle, fields } | EffectKind::End { handle, fields } => {
                let word = if matches!(e.kind, EffectKind::Event { .. }) {
                    "event"
                } else {
                    "end"
                };
                let mut s = format!("expect {word} on {}", expr(handle));
                for (name, v) in fields {
                    s.push_str(&format!(", {} {}", name.name, value(v)));
                }
                s
            }
        }
    };
    let line = lay_out(&line, ", ", e.within.as_ref(), e.where_.as_ref(), indent);
    let Some(each) = &e.each else {
        return line;
    };
    // `for each` goes at the end of the line, or on a line of its own when it does not fit.
    let clause = each_clause(each);
    let last = line.rsplit('\n').next().unwrap_or(&line);
    let at = if line.contains('\n') { 0 } else { indent };
    if fits(at, &format!("{last} {clause}")) {
        format!("{line} {clause}")
    } else {
        format!("{line}\n{}{clause}", " ".repeat(indent + 2))
    }
}

/// A JSON object with one field per line, the closing brace at `indent`.
fn broken(e: &Expr, indent: usize) -> String {
    if let ExprKind::Each(b) = &e.kind {
        // `[<body> for each …]`, with the body and its binder on a line of their own.
        let pad = " ".repeat(indent + 2);
        let line = format!("{pad}{} {}", prec_expr(&b.body, 1), binder(b));
        let line = if fits(0, &line) {
            line
        } else {
            format!("{pad}{} {}", broken(&b.body, indent + 2), binder(b))
        };
        return format!("[\n{line}\n{}]", " ".repeat(indent));
    }
    let ExprKind::Object {
        spread,
        fields,
        rest,
    } = &e.kind
    else {
        return expr(e);
    };
    let pad = " ".repeat(indent + 2);
    let mut s = String::from("{\n");
    if let Some(x) = spread {
        s.push_str(&format!("{pad}...{},\n", prec_expr(x, POSTFIX)));
    }
    for f in fields {
        let head = format!("{pad}{}: ", json_key(&f.key));
        let line = format!("{head}{},", expr(&f.value));
        if fits(0, &line) {
            s.push_str(&line);
        } else {
            s.push_str(&head);
            s.push_str(&broken(&f.value, indent + 2));
            s.push(',');
        }
        s.push('\n');
    }
    if *rest {
        s.push_str(&format!("{pad}...\n"));
    }
    s.push_str(&" ".repeat(indent));
    s.push('}');
    s
}

/// A field name as JSON writes it.
fn json_key(key: &str) -> String {
    let mut s = String::from("\"");
    for c in key.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '{' => s.push_str("\\{"),
            '}' => s.push_str("\\}"),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

/// An expression in canonical form, with only the parentheses its meaning needs.
pub fn expr(e: &Expr) -> String {
    prec_expr(e, 0)
}

const NOT: u8 = 3;
const NEG: u8 = 7;
const POSTFIX: u8 = 8;

fn precedence(e: &Expr) -> u8 {
    match &e.kind {
        ExprKind::Binary(op, ..) => op.precedence(),
        ExprKind::Not(_) => NOT,
        ExprKind::Neg(_) => NEG,
        ExprKind::ForEach(_) => 0,
        ExprKind::Num(n) if *n < 0 => NEG,
        _ => POSTFIX + 1,
    }
}

fn prec_expr(e: &Expr, min: u8) -> String {
    let s = match &e.kind {
        ExprKind::Num(n) => n.to_string(),
        ExprKind::Bool(b) => b.to_string(),
        ExprKind::Null => "null".into(),
        ExprKind::Name(n) => n.clone(),
        ExprKind::EmptyMap => "empty map".into(),
        ExprKind::EmptySet => "empty set".into(),
        ExprKind::Neg(inner) => format!("-{}", prec_expr(inner, NEG)),
        ExprKind::Any(name) => format!("any {}", name.name),
        ExprKind::Read(dependency, resource) => format!("{}.{}", dependency.name, resource.name),
        ExprKind::Object {
            spread,
            fields,
            rest,
        } => {
            let mut parts: Vec<String> = spread
                .iter()
                .map(|x| format!("...{}", prec_expr(x, POSTFIX)))
                .collect();
            parts.extend(
                fields
                    .iter()
                    .map(|f| format!("{}: {}", json_key(&f.key), expr(&f.value))),
            );
            if *rest {
                parts.push("...".into());
            }
            format!("{{{}}}", parts.join(", "))
        }
        ExprKind::Count(inner) => format!("count({})", expr(inner)),
        ExprKind::ForEach(b) => format!("{} {}", prec_expr(&b.body, 1), binder(b)),
        ExprKind::Sum(b) => format!("sum of {} {}", prec_expr(&b.body, 1), binder(b)),
        ExprKind::Each(b) => format!("[{} {}]", prec_expr(&b.body, 1), binder(b)),
        ExprKind::List { items, rest } => {
            let mut items: Vec<String> = items.iter().map(expr).collect();
            if *rest {
                items.push("...".into());
            }
            format!("[{}]", items.join(", "))
        }
        ExprKind::Raw { text, .. } => raw(text, 0),
        ExprKind::Duration(n, unit) => format!("{n}{}", unit.as_str()),
        ExprKind::Size(n, unit) => format!("{n}{}", unit.as_str()),
        ExprKind::Index(m, k) => format!("{}[{}]", prec_expr(m, POSTFIX), expr(k)),
        ExprKind::As(inner, form) => format!("{} as {}", prec_expr(inner, POSTFIX), form.as_str()),
        ExprKind::Not(inner) => format!("not {}", prec_expr(inner, NOT)),
        ExprKind::Binary(op, l, r) => {
            let p = op.precedence();
            // `and`, `or`, `+`, `-` and `*` group to the left; comparisons do not chain.
            let (lmin, rmin) = if p == 4 { (p + 1, p + 1) } else { (p, p + 1) };
            format!(
                "{} {} {}",
                prec_expr(l, lmin),
                op.as_str(),
                prec_expr(r, rmin)
            )
        }
        ExprKind::Str(parts) => {
            let mut s = String::from("\"");
            for part in parts {
                match part {
                    StrPart::Lit(text) => {
                        for c in text.chars() {
                            match c {
                                '"' => s.push_str("\\\""),
                                '\\' => s.push_str("\\\\"),
                                '{' => s.push_str("\\{"),
                                '}' => s.push_str("\\}"),
                                '\n' => s.push_str("\\n"),
                                '\t' => s.push_str("\\t"),
                                c => s.push(c),
                            }
                        }
                    }
                    StrPart::Interp(inner) => {
                        s.push('{');
                        s.push_str(&expr(inner));
                        s.push('}');
                    }
                }
            }
            s.push('"');
            s
        }
    };
    if precedence(e) < min {
        format!("({s})")
    } else {
        s
    }
}

/// `for each <name> in <collection>`.
fn binder(b: &Binder) -> String {
    let mut s = format!(
        "for each {} in {}",
        b.name.name,
        prec_expr(&b.collection, POSTFIX)
    );
    if let Some(f) = &b.filter {
        s.push_str(&format!(" where {}", prec_expr(f, 1)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse;

    fn fmt(src: &str) -> String {
        file(&parse(src).unwrap(), src)
    }

    #[test]
    fn raw_text_and_protocol_blocks() {
        let src = "protocol graphql {\n  schema = \"s.graphql\"\n}\n\naction a() {\n  do graphql \"\"\"\n        query {\n          me { name }\n        }\n  \"\"\" on api with variables {\"x\": 1}\n  expect errors [{\"path\": [\"me\"], ...}, ...]\n}\n";
        let want = "protocol graphql {\n  schema = \"s.graphql\"\n}\n\naction a() {\n  do graphql \"\"\"\n    query {\n      me { name }\n    }\n  \"\"\" on api with variables {\"x\": 1}\n  expect errors [{\"path\": [\"me\"], ...}, ...]\n}\n";
        assert_eq!(fmt(src), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn messy_input_becomes_canonical() {
        let messy = "// A store.\nservice s{port api=1 image=\"i\"}\nstate a=empty map\nstate b = 0\nrandom k=earlier k or text matching /[a-z]{1,3}/\naction put( key from k ){do http PUT \"/kv/{key}\" on api with body key\nwhen key in a->expect status 200,body \"\"\n// New keys.\notherwise->expect status 201\nafterwards a[key]=key}\ninvariant small{\n// At most one.\ncount(a)<=1\nb>= 0 for each k in a}\n";
        let want = "// A store.\nservice s {\n  image = \"i\"\n  port api = 1\n}\n\nstate a = empty map\nstate b = 0\n\nrandom k = earlier k or text matching /[a-z]{1,3}/\n\naction put(key from k) {\n  do http PUT \"/kv/{key}\" on api with body key\n  when key in a -> expect status 200, body \"\"\n  // New keys.\n  otherwise     -> expect status 201\n  afterwards a[key] = key\n}\n\ninvariant small {\n  // At most one.\n  count(a) <= 1\n  b >= 0 for each k in a\n}\n";
        assert_eq!(fmt(messy), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn a_blank_line_separates_groups_of_states_and_randoms() {
        let src = "state a = 0\nstate b = 0\n\n  \nstate c = 0\nrandom k = text\n\n// Values.\nrandom v = text\nrandom w = text\n";
        let want = "state a = 0\nstate b = 0\n\nstate c = 0\n\nrandom k = text\n\n// Values.\nrandom v = text\nrandom w = text\n";
        assert_eq!(fmt(src), want);
    }

    #[test]
    fn parentheses_only_where_needed() {
        let src = "state x = (a or b) and not (c = d) and (e or f or g)\n";
        assert_eq!(
            fmt(src),
            "state x = (a or b) and not c = d and (e or f or g)\n"
        );
        let src = "state x = not (a and b)\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn as_keeps_the_parentheses_it_needs() {
        let src = "state x = (now + ttl) as unix seconds = (a) as seconds + 1\n";
        assert_eq!(
            fmt(src),
            "state x = (now + ttl) as unix seconds = a as seconds + 1\n"
        );
    }

    #[test]
    fn within_comes_last_and_breaks_first() {
        let src = "action a() {\ndo http GET \"/\" on api\nwhen x->expect status 200,within 10ms+1ms*n where n>0\notherwise->{\nexpect within 50ms\nexpect http POST \"/capture\" on \"analytics.test:80\" with body {\"event\": \"created\", \"name\": name}, within 50ms\nexpect http POST \"/capture\" on \"analytics.test:80\" with body {\"event\": \"canvas_created\", \"name\": name, \"size\": 1}, within 50ms\n}\n}\n";
        let want = r#"action a() {
  do http GET "/" on api
  when x    -> expect status 200, within 10ms + 1ms * n where n > 0
  otherwise -> {
    expect within 50ms
    expect http POST "/capture" on "analytics.test:80" with body {"event": "created", "name": name},
      within 50ms
    expect http POST "/capture" on "analytics.test:80" with body {
      "event": "canvas_created",
      "name": name,
      "size": 1,
    }, within 50ms
  }
}
"#;
        assert_eq!(fmt(src), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn multiplication_and_sizes() {
        let src = "service s {\n  image = \"i\"\n  memory_limit = 40MiB\n}\n\nstate x = (a + b) * 2 + a * (b - 1) * 3\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn binders() {
        let src =
            "state x = (sum of (m[k]) for each k in (m)) = n and (m[k] > 0 for each k in m)\n";
        assert_eq!(
            fmt(src),
            "state x = sum of m[k] for each k in m = n and (m[k] > 0 for each k in m)\n"
        );
        let src = "state x = a > 0 and b > 0 for each k in m\n";
        assert_eq!(fmt(src), src);
        let src = "state x = sum of m[k] for each k in m where k != 0 and m[k] > 1\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn events_close_and_for_each_lines() {
        let src = "action a(s from subs) {\n  do close  s\n  afterwards s not in listening\n}\n\naction b() {\n  do http GET \"/\" on api\n  expect status 200\n  expect event on s, data {\"a\": 1}, within 100ms for each s in listening where listening[s] = 1\n  expect end on s for each s in listening\n}\n";
        assert_eq!(
            fmt(src),
            "action a(s from subs) {\n  do close s\n  afterwards s not in listening\n}\n\naction b() {\n  do http GET \"/\" on api\n  expect status 200\n  expect event on s, data {\"a\": 1}, within 100ms for each s in listening where listening[s] = 1\n  expect end on s for each s in listening\n}\n"
        );
    }
}
