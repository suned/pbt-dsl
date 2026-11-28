//! The canonical layout (ADR 0012): two-space indentation, a blank line between declarations (consecutive
//! `state` lines, consecutive `random` lines and consecutive `let` lines stay together, unless the author
//! separated them with a blank line), one rule per line or block with the `->` of an action's rules aligned, long lines broken
//! as calls are (ADR 0040), and comments kept on their own lines.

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
                        | (ItemKind::Let { .. }, ItemKind::Let { .. })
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
            for (i, e) in sorted_entries(entries).iter().enumerate() {
                if let EntryKind::Platform(p) = &e.kind {
                    // The platform's block is set apart from the lines before it by a blank line.
                    if i > 0 {
                        out.push('\n');
                    }
                    comments(out, &e.comments, "  ");
                    out.push_str(&format!("  platform {} {{\n", p.name.name));
                    block_entries(out, &p.entries, false);
                    comments(out, &p.trailing, "    ");
                    out.push_str("  }\n");
                    continue;
                }
                service_entry(out, e, "  ");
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
            match &d.plays {
                Plays::Imitate { imitation, entries } => {
                    out.push_str(&format!(
                        "  imitate {} at {}\n",
                        imitation.name,
                        d.at.as_ref().map(expr).unwrap_or_default()
                    ));
                    block_entries(out, entries, true);
                }
                Plays::Spec { file, settings } => {
                    match &d.at {
                        Some(at) => out.push_str(&format!(
                            "  specification {} at {}\n",
                            expr(file),
                            expr(at)
                        )),
                        None => out.push_str(&format!("  specification {}\n", expr(file))),
                    }
                    for setting in settings {
                        comments(out, &setting.comments, "  ");
                        out.push_str(&format!(
                            "  {} = {}\n",
                            setting.name.name,
                            text_value(&setting.value, 2)
                        ));
                    }
                }
                Plays::Run {
                    image,
                    entries,
                    setups,
                } => {
                    out.push_str(&format!(
                        "  run {} at {}\n",
                        expr(image),
                        d.at.as_ref().map(expr).unwrap_or_default()
                    ));
                    for e in sorted_entries(entries) {
                        service_entry(out, e, "  ");
                    }
                    // The setup's block is set apart from the lines before it by a blank line, as a
                    // platform's is.
                    for setup in setups {
                        out.push('\n');
                        comments(out, &setup.comments, "  ");
                        out.push_str("  setup {\n");
                        for e in sorted_entries(&setup.entries) {
                            service_entry(out, e, "    ");
                        }
                        if !setup.entries.is_empty() && !setup.outputs.is_empty() {
                            out.push('\n');
                        }
                        for o in &setup.outputs {
                            comments(out, &o.comments, "    ");
                            out.push_str(&format!("    output {}\n", o.name.name));
                        }
                        comments(out, &setup.trailing, "    ");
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
        ItemKind::Let { name, value } => {
            out.push_str(&let_line(name, value, 0));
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
                out.push_str(&format!("  {}\n", value_item("", &c.expr, "", 2)));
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
    "ready_timeout",
    "memory_limit",
    "setting",
    "platform",
];

/// The lines of a `dependency` block after `imitate`, or of a `platform` block (ADR 0043), whose own lines
/// are indented by `indent` spaces. A resource with settings is set apart from what comes before it by a
/// blank line; `after_line` says whether the block has a line before its first entry, as `imitate` is.
fn block_entries(out: &mut String, entries: &[BlockEntry], after_line: bool) {
    let indent = if after_line { "  " } else { "    " };
    for (i, entry) in entries.iter().enumerate() {
        match entry {
            BlockEntry::Setting(setting) => {
                comments(out, &setting.comments, indent);
                let head = format!("{} = ", setting.name.name);
                out.push_str(&format!(
                    "{indent}{}\n",
                    value_item(&head, &setting.value, "", indent.len())
                ));
            }
            BlockEntry::Resource(r) => {
                let braced = !r.settings.is_empty() || !r.trailing.is_empty();
                if braced && (after_line || i > 0) {
                    out.push('\n');
                }
                comments(out, &r.comments, indent);
                let head = format!("{indent}{} {}", r.kind.name, r.name.name);
                if let Some(v) = &r.value {
                    out.push_str(&format!("{head} = {}\n", expr(v)));
                } else if !braced {
                    out.push_str(&format!("{head}\n"));
                } else {
                    out.push_str(&format!("{head} {{\n"));
                    for setting in &r.settings {
                        comments(out, &setting.comments, &format!("{indent}  "));
                        let head = format!("{} = ", setting.name.name);
                        out.push_str(&format!(
                            "{indent}  {}\n",
                            value_item(&head, &setting.value, "", indent.len() + 2)
                        ));
                    }
                    comments(out, &r.trailing, &format!("{indent}  "));
                    out.push_str(&format!("{indent}}}\n"));
                }
            }
        }
    }
}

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
        for w in &mut widths[i..j] {
            *w = width;
        }
        i = j.max(i + 1);
    }

    for (stmt, width) in b.stmts.iter().zip(widths) {
        comments(out, &stmt.comments, &pad);
        out.push_str(&pad);
        match &stmt.kind {
            StmtKind::When(_, outcome) | StmtKind::Otherwise(outcome) => {
                let h = head(stmt).expect("a rule");
                let h = format!("{h:width$} -> ");
                match outcome {
                    // A rule is one line, or a block when the line does not fit (ADR 0040).
                    Outcome::Line(e) => {
                        let one = one_line(
                            &format!("{h}expect response"),
                            e.within.as_ref(),
                            &named(&e.fields),
                        );
                        if fits(indent, &one) {
                            out.push_str(&one);
                        } else {
                            out.push_str(&format!("{h}{{\n{pad}  "));
                            out.push_str(&response("expect response", e, indent + 2));
                            out.push_str(&format!("\n{pad}}}"));
                        }
                    }
                    Outcome::Block(inner) => {
                        out.push_str(&format!("{h}{{\n"));
                        statements(out, inner, indent + 2);
                        out.push_str(&pad);
                        out.push('}');
                    }
                    Outcome::Alternatives(blocks) => {
                        out.push_str(&h);
                        out.push_str(&alternatives_of(blocks, indent));
                    }
                }
            }
            kind => out.push_str(&statement(kind, indent)),
        }
        out.push('\n');
    }
    comments(out, &b.trailing, &pad);
}

/// A statement other than a rule, at `indent`.
fn statement(kind: &StmtKind, indent: usize) -> String {
    match kind {
        StmtKind::Request(r) => request(r, indent),
        StmtKind::Close(protocol, h, closing) => {
            format!("do {} {} {}", protocol.name, closing.word(), expr(h))
        }
        StmtKind::Advance(d) => format!("do clock advance {}", expr(d)),
        StmtKind::Operation(op) => line(&operation("do ", op), None, &named(&op.with), indent),
        StmtKind::Expect(e) => response("expect response", e, indent),
        StmtKind::Effect(e) => match &e.each {
            None => effect(e, indent),
            Some(each) => repeated(each, indent, |indent| effect(e, indent)),
        },
        StmtKind::Afterwards(Post::Becomes(t, v)) => becomes(t, v, indent),
        StmtKind::Afterwards(Post::BecomesEach(t, v, each)) => {
            repeated(each, indent, |indent| becomes(t, v, indent))
        }
        StmtKind::Afterwards(Post::Fact(e)) => format!("afterwards {}", expr(e)),
        StmtKind::ForEach(each, inner) => {
            let mut s = format!("{} {{\n", each_head(each));
            statements(&mut s, inner, indent + 2);
            s.push_str(&" ".repeat(indent));
            s.push('}');
            s
        }
        StmtKind::Alternatives(blocks) => alternatives_of(blocks, indent),
        StmtKind::Let(name, value) => let_line(name, value, indent),
        StmtKind::When(..) | StmtKind::Otherwise(_) => {
            unreachable!("rules are laid out by `statements`")
        }
    }
}

/// `{ … } or { … }`, each block's lines indented one level more than `indent` (ADR 0031).
fn alternatives_of(blocks: &[Block], indent: usize) -> String {
    let mut s = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 {
            s.push_str(" or ");
        }
        s.push_str("{\n");
        statements(&mut s, b, indent + 2);
        s.push_str(&" ".repeat(indent));
        s.push('}');
    }
    s
}

/// One line in a `for each` block of its own.
fn repeated(each: &Each, indent: usize, line: impl Fn(usize) -> String) -> String {
    format!(
        "{} {{\n{}{}\n{}}}",
        each_head(each),
        " ".repeat(indent + 2),
        line(indent + 2),
        " ".repeat(indent)
    )
}

/// `for each <name> in <collection> [if <condition>]`.
fn each_head(each: &Each) -> String {
    let mut s = format!("for each {} in {}", each.name.name, expr(&each.collection));
    if let Some(f) = &each.filter {
        s.push_str(&format!(" if {}", expr(f)));
    }
    s
}

/// The fields after `with`, by name.
fn named(with: &[(Ident, Expr)]) -> Vec<(&str, &Expr)> {
    with.iter().map(|(n, v)| (n.name.as_str(), v)).collect()
}

/// `let <name> = <value>`, the value broken when it does not fit (ADR 0054).
fn let_line(name: &Ident, value: &Expr, indent: usize) -> String {
    value_item(&format!("let {} = ", name.name), value, "", indent)
}

/// `afterwards <target> becomes <value>`, the value broken when it does not fit.
fn becomes(t: &Expr, v: &Expr, indent: usize) -> String {
    value_item(&format!("afterwards {} becomes ", expr(t)), v, "", indent)
}

/// The head of an operation of a dependency after `prefix` (ADR 0038, 0040), up to its fields.
fn operation(prefix: &str, op: &Operation) -> String {
    let mut line = format!("{prefix}{} {}", op.imitation.name, op.name.name);
    for h in &op.head {
        line.push(' ');
        line.push_str(&expr(h));
    }
    if let Some(p) = &op.place {
        line.push_str(&format!(
            " {} {}.{}",
            p.word.name, p.dependency.name, p.resource.name
        ));
    }
    line
}

/// A request line (ADR 0032, 0040).
/// A `service` block's entries in a fixed order, so that every block reads the same way. Comments move with
/// their entry.
fn sorted_entries(entries: &[ServiceEntry]) -> Vec<&ServiceEntry> {
    let mut entries: Vec<&ServiceEntry> = entries.iter().collect();
    entries.sort_by_key(|e| ENTRY_ORDER.iter().position(|w| *w == e.kind.word()));
    entries
}

/// One line of a `service` block, a run dependency or a setup, other than a platform, with its comments.
fn service_entry(out: &mut String, e: &ServiceEntry, indent: &str) {
    comments(out, &e.comments, indent);
    let line = match &e.kind {
        EntryKind::Image(v)
        | EntryKind::Workdir(v)
        | EntryKind::Command(v)
        | EntryKind::ReadyTimeout(v)
        | EntryKind::MemoryLimit(v) => format!("{} = {}", e.kind.word(), expr(v)),
        EntryKind::Layer { dir, at } => format!("layer {} at {}", expr(dir), expr(at)),
        EntryKind::Env { name, value } => format!("env {} = {}", name.name, expr(value)),
        EntryKind::Setting(name) => format!("setting {}", name.name),
        EntryKind::Platform(_) => unreachable!("a platform is written as a block"),
    };
    out.push_str(&format!("{indent}{line}\n"));
}

fn request(r: &Request, indent: usize) -> String {
    let head: Vec<String> = r
        .head
        .iter()
        .map(|h| match h {
            HeadArg::Word(w) => w.name.clone(),
            HeadArg::Expr(e) => text_value(e, indent),
        })
        .collect();
    let target = match &r.port {
        Some(port) => format!("{}.{}", r.service.name, port.name),
        None => r.service.name.clone(),
    };
    let head = format!("do {} {} to {target}", r.protocol.name, head.join(" "));
    line(&head, None, &named(&r.with), indent)
}

/// `expect response` after `head`.
fn response(head: &str, e: &Expect, indent: usize) -> String {
    line(head, e.within.as_ref(), &named(&e.fields), indent)
}

/// An effect line (ADR 0021, 0040).
fn effect(e: &Effect, indent: usize) -> String {
    let (head, with) = match &e.kind {
        EffectKind::File {
            change,
            path,
            contents,
        } => (
            format!("expect file {} at {}", change.as_str(), expr(path)),
            contents.iter().map(|c| ("contents", c)).collect(),
        ),
        EffectKind::Http {
            method,
            path,
            destination,
            from,
            fields,
            answered,
        } => {
            let mut head = format!("expect http {} {}", method.name, expr(path));
            if let Some(d) = destination {
                head.push_str(&format!(" to {}", expr(d)));
            }
            if let Some(f) = from {
                head.push_str(&format!(" from {}", f.name));
            }
            let head = eventually(e, &head);
            let mut s = line(&head, e.within.as_ref(), &named(fields), indent);
            if !answered.is_empty() {
                // `answered` goes on a line of its own at the head's indentation when the line breaks
                // (ADR 0031).
                let one = one_line("", None, &named(answered));
                let one = format!("answered{one}");
                if !s.contains('\n') && fits_last(indent, &format!("{s} {one}")) {
                    s.push_str(&format!(" {one}"));
                } else {
                    s.push_str(&format!(
                        "\n{}{}",
                        " ".repeat(indent),
                        line("answered", None, &named(answered), indent)
                    ));
                }
            }
            return with_block(e, s, indent);
        }
        EffectKind::Connection {
            destination,
            contents,
        } => (
            format!("expect connection to {}", expr(destination)),
            contents.iter().map(|c| ("contents", c)).collect(),
        ),
        EffectKind::Dependency(op) => (operation("expect ", op), named(&op.with)),
        EffectKind::Event { handle, fields } => {
            (format!("expect event on {}", expr(handle)), named(fields))
        }
        EffectKind::End { handle, fields } => {
            (format!("expect end on {}", expr(handle)), named(fields))
        }
    };
    let head = eventually(e, &head);
    with_block(e, line(&head, e.within.as_ref(), &with, indent), indent)
}

/// An effect line's head, after `eventually` if the line has it (ADR 0052).
fn eventually(e: &Effect, head: &str) -> String {
    if e.eventually.is_some() {
        format!("eventually {head}")
    } else {
        head.to_string()
    }
}

/// An effect line, and the block after it, `-> { … }`, if it has one (ADR 0052).
fn with_block(e: &Effect, mut s: String, indent: usize) -> String {
    if let Some(b) = &e.block {
        s.push_str(&format!("\n{}-> {{\n", " ".repeat(indent)));
        statements(&mut s, b, indent + 2);
        s.push_str(&" ".repeat(indent));
        s.push('}');
    }
    s
}

/// A `do` or `expect` line at `indent`: its head, then `within` and the fields after `with`, each if it is
/// there. It is one line when it fits. Otherwise, as a call breaks (ADR 0040), the fields go one on each line
/// below the head, and a value still too long is broken in turn. The head and `within` are not broken.
fn line(head: &str, within: Option<&Expr>, with: &[(&str, &Expr)], indent: usize) -> String {
    let one = one_line(head, within, with);
    if fits_last(indent, &one) {
        return one;
    }
    let mut s = head.to_string();
    if let Some(d) = within {
        s.push_str(&format!(" within {}", expr(d)));
    }
    if !with.is_empty() {
        s.push_str(" with");
        let pad = " ".repeat(indent + 2);
        for (i, (n, v)) in with.iter().enumerate() {
            // Fields have no closing bracket, so the last has no comma after it.
            let comma = if i + 1 < with.len() { "," } else { "" };
            s.push_str(&format!(
                "\n{pad}{}{comma}",
                value_item(&format!("{n} "), v, comma, indent + 2)
            ));
        }
    }
    s
}

/// A `do` or `expect` line on one line.
fn one_line(head: &str, within: Option<&Expr>, with: &[(&str, &Expr)]) -> String {
    let mut s = head.to_string();
    if let Some(d) = within {
        s.push_str(&format!(" within {}", expr(d)));
    }
    if !with.is_empty() {
        let fields: Vec<String> = with
            .iter()
            .map(|(n, v)| format!("{n} {}", expr(v)))
            .collect();
        s.push_str(&format!(" with {}", fields.join(", ")));
    }
    s
}

/// `prefix` and then `v`, at `indent`: on one line with `suffix` after it if that fits, and otherwise with
/// `v` broken, one element or field on each line, if it is a list or an object.
fn value_item(prefix: &str, v: &Expr, suffix: &str, indent: usize) -> String {
    let one = format!("{prefix}{}", text_value(v, indent));
    if fits_last(indent, &format!("{one}{suffix}")) {
        return one;
    }
    format!("{prefix}{}", broken(v, indent))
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

/// Whether the last line of `s` fits: a line after a `"""…"""` block starts at its closing quotes, which are
/// already indented, and the block's own lines are written as they are.
fn fits_last(indent: usize, s: &str) -> bool {
    match s.rsplit_once('\n') {
        Some((_, last)) => fits(0, last),
        None => fits(indent, s),
    }
}

/// `any <name> where <condition>` that does not fit on its line, at `indent` (ADR 0042): `where` and its
/// condition on a line of its own, one level deeper, and when that is still too long, each condition joined
/// by `and` on a line of its own at that level, starting with `and`.
fn any_where(name: &Ident, w: &Expr, indent: usize) -> String {
    let pad = " ".repeat(indent + 2);
    let one = format!("where {}", expr(w));
    if fits(indent + 2, &format!("{one},")) {
        return format!("any {}\n{pad}{one}", name.name);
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
    let lines: Vec<String> = parts
        .iter()
        .map(|c| prec_expr(c, BinOp::And.precedence() + 1))
        .collect();
    format!(
        "any {}\n{pad}where {}",
        name.name,
        lines.join(&format!("\n{pad}and "))
    )
}

/// A list or an object with one element or field on each line, each followed by a comma, and the closing
/// bracket at `indent`; any other value on one line.
fn broken(e: &Expr, indent: usize) -> String {
    let pad = " ".repeat(indent + 2);
    let close = " ".repeat(indent);
    match &e.kind {
        // `[<body> for each …]`, with the body and its binder on a line of their own.
        ExprKind::Each(b) => {
            let body = value_item("", &b.body, &format!(" {}", binder(b)), indent + 2);
            format!("[\n{pad}{body} {}\n{close}]", binder(b))
        }
        // `all(…)` and `sum(…)` as a call is broken: the body and its binder on a line of their own, or
        // each on one when that does not fit.
        ExprKind::All(b) | ExprKind::Sum(b) => {
            let name = if matches!(e.kind, ExprKind::All(_)) {
                "all"
            } else {
                "sum"
            };
            let one = format!("{} {}", expr(&b.body), binder(b));
            if fits(indent + 2, &one) {
                format!("{name}(\n{pad}{one}\n{close})")
            } else {
                let body = value_item("", &b.body, "", indent + 2);
                format!("{name}(\n{pad}{body}\n{pad}{}\n{close})", binder(b))
            }
        }
        ExprKind::List { items, rest } => {
            let mut s = String::from("[\n");
            for x in items {
                s.push_str(&format!("{pad}{},\n", value_item("", x, ",", indent + 2)));
            }
            if *rest {
                s.push_str(&format!("{pad}...\n"));
            }
            s.push_str(&close);
            s.push(']');
            s
        }
        ExprKind::Object {
            spread,
            fields,
            rest,
        } => {
            let mut s = String::from("{\n");
            if let Some(x) = spread {
                s.push_str(&format!("{pad}...{},\n", prec_expr(x, POSTFIX)));
            }
            for f in fields {
                let key = format!("{}: ", json_key(&f.key));
                s.push_str(&format!(
                    "{pad}{},\n",
                    value_item(&key, &f.value, ",", indent + 2)
                ));
            }
            if *rest {
                s.push_str(&format!("{pad}...\n"));
            }
            s.push_str(&close);
            s.push('}');
            s
        }
        ExprKind::Any(name, Some(w)) => any_where(name, w, indent),
        // A comparison whose left side is an object or a list, such as `{…} in eventbridge.shop`, breaks
        // that side.
        ExprKind::Binary(op, l, r)
            if op.precedence() == 4
                && matches!(l.kind, ExprKind::Object { .. } | ExprKind::List { .. }) =>
        {
            format!(
                "{} {} {}",
                broken(l, indent),
                op.as_str(),
                prec_expr(r, op.precedence() + 1)
            )
        }
        _ => text_value(e, indent),
    }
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
        ExprKind::Num(n) if *n < 0 => NEG,
        // Its condition runs to the end of the value, so it is in parentheses inside another expression.
        ExprKind::Any(_, Some(_)) => 0,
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
        ExprKind::Any(name, None) => format!("any {}", name.name),
        ExprKind::Any(name, Some(w)) => format!("any {} where {}", name.name, expr(w)),
        ExprKind::New(name) => format!("new {}", name.name),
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
        ExprKind::All(b) => format!("all({} {})", expr(&b.body), binder(b)),
        ExprKind::Sum(b) => format!("sum({} {})", expr(&b.body), binder(b)),
        ExprKind::Each(b) => format!("[{} {}]", expr(&b.body), binder(b)),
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
        ExprKind::Convert(inner, form) => format!("{}({})", form.as_str(), expr(inner)),
        ExprKind::Json(inner) => format!("json({})", expr(inner)),
        ExprKind::HmacSha256(key, text) => format!("hmac_sha256({}, {})", expr(key), expr(text)),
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

/// `for each <name> in <collection> [if <condition>]`.
fn binder(b: &Binder) -> String {
    let mut s = format!("for each {} in {}", b.name.name, expr(&b.collection));
    if let Some(f) = &b.filter {
        s.push_str(&format!(" if {}", expr(f)));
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
        let src = "protocol graphql {\n  schema = \"s.graphql\"\n}\n\naction a() {\n  do graphql \"\"\"\n        query {\n          me { name }\n        }\n  \"\"\" to s.api with variables {\"x\": 1}\n  expect response with errors [{\"path\": [\"me\"], ...}, ...]\n}\n";
        let want = "protocol graphql {\n  schema = \"s.graphql\"\n}\n\naction a() {\n  do graphql \"\"\"\n    query {\n      me { name }\n    }\n  \"\"\" to s.api with variables {\"x\": 1}\n  expect response with errors [{\"path\": [\"me\"], ...}, ...]\n}\n";
        assert_eq!(fmt(src), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn a_platform_block_comes_last_and_its_resources_take_three_forms() {
        // Formatting does not check the platform's declaration, so a resource of each form can be shown.
        let messy = "service f{platform p{timeout=2s url public\nsource events{queue=sqs.events} port api=1} command=[\"./f\"]}\n";
        let want = "service f {\n  command = [\"./f\"]\n\n  platform p {\n    timeout = 2s\n    url public\n\n    source events {\n      queue = sqs.events\n    }\n    port api = 1\n  }\n}\n";
        assert_eq!(fmt(messy), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn a_run_dependency_has_its_entries_in_order_and_its_setup_last() {
        let messy = "dependency d{run \"i\" at \"d.test:1\" ready_timeout=2s\n// Tables.\nsetup{output t\n// The CLI.\nimage=\"cli\" command=[\"./s\"]\n// Done.\n} command=[\"./d\"]}\naction a(){do http GET \"/\" to d}\n";
        let want = "dependency d {\n  run \"i\" at \"d.test:1\"\n  command = [\"./d\"]\n  ready_timeout = 2s\n\n  // Tables.\n  setup {\n    // The CLI.\n    image = \"cli\"\n    command = [\"./s\"]\n\n    output t\n    // Done.\n  }\n}\n\naction a() {\n  do http GET \"/\" to d\n}\n";
        assert_eq!(fmt(messy), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn messy_input_becomes_canonical() {
        let messy = "// A store.\nservice s{platform server{port api=1} image=\"i\"}\nstate a=empty map\nstate b = 0\nrandom k=earlier k or text matching /[a-z]{1,3}/\naction put( key from k ){do http PUT \"/kv/{key}\" to s.api with body key\nwhen key in a->expect response with status 200,body \"\"\n// New keys.\notherwise->expect response with status 201\nafterwards a[key]==key}\ninvariant small{\n// At most one.\ncount(a)<=1\nall(b>= 0 for each k in a)}\n";
        let want = "// A store.\nservice s {\n  image = \"i\"\n\n  platform server {\n    port api = 1\n  }\n}\n\nstate a = empty map\nstate b = 0\n\nrandom k = earlier k or text matching /[a-z]{1,3}/\n\naction put(key from k) {\n  do http PUT \"/kv/{key}\" to s.api with body key\n  when key in a -> expect response with status 200, body \"\"\n  // New keys.\n  otherwise     -> expect response with status 201\n  afterwards a[key] == key\n}\n\ninvariant small {\n  // At most one.\n  count(a) <= 1\n  all(b >= 0 for each k in a)\n}\n";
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
        let src = "state x = (a or b) and not (c == d) and (e or f or g)\n";
        assert_eq!(
            fmt(src),
            "state x = (a or b) and not c == d and (e or f or g)\n"
        );
        let src = "state x = not (a and b)\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn let_lines_stay_together_and_break_as_values_do() {
        let src = "let a=1\nlet b = a+1\nstate s = empty map\naction x() {\ndo http GET \"/\" to s.api\nlet total = sum(s[k][\"quantity\"] * s[k][\"unit_price\"] for each k in s) + a + b\nlet o = {\"id\": total, \"name\": \"a name long enough to break the line\", \"status\": \"placed\", \"more\": b}\nwhen total == 0 -> expect response with status 200\notherwise -> expect response with status 201, body o\n}\n";
        let want = r#"let a = 1
let b = a + 1

state s = empty map

action x() {
  do http GET "/" to s.api
  let total = sum(s[k]["quantity"] * s[k]["unit_price"] for each k in s) + a + b
  let o = {
    "id": total,
    "name": "a name long enough to break the line",
    "status": "placed",
    "more": b,
  }
  when total == 0 -> expect response with status 200
  otherwise       -> expect response with status 201, body o
}
"#;
        assert_eq!(fmt(src), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn operations_are_calls() {
        let src = "state x = unix_seconds((now + ttl)) == seconds(a) + 1 and (sum((m[k]) for each k in (m)) == n)\n";
        assert_eq!(
            fmt(src),
            "state x = unix_seconds(now + ttl) == seconds(a) + 1 and sum(m[k] for each k in m) == n\n"
        );
        let src = "state x = all(m[k] > 0 and k != 1 for each k in m if k != 0) and [k for each k in m]\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn a_long_line_breaks_as_a_call_does() {
        let src = "action a() {\ndo http GET \"/\" to s.api\nwhen x->expect response within 10ms+1ms*n with status any c where c>n\notherwise->{\nexpect response within 50ms\nexpect http POST \"/capture\" to \"analytics.test:80\" within 50ms with body {\"event\": \"created\", \"name\": name}\nexpect http POST \"/capture\" to \"analytics.test:80\" within 50ms with body {\"event\": \"canvas_created\", \"name\": name, \"size\": 1, \"colour\": \"#ffffff\"}\nexpect response with status 201, body {\"id\": any id where id > 0 and id not in issued, \"balance\": 0, \"reference\": reference}\n}\nwhen y -> expect response within 50ms with status 404, body {\"error\": \"not_found\", \"detail\": \"there is no such canvas\"}\n}\n";
        let want = r##"action a() {
  do http GET "/" to s.api
  when x    -> expect response within 10ms + 1ms * n with status any c where c > n
  otherwise -> {
    expect response within 50ms
    expect http POST "/capture" to "analytics.test:80" within 50ms with
      body {"event": "created", "name": name}
    expect http POST "/capture" to "analytics.test:80" within 50ms with
      body {"event": "canvas_created", "name": name, "size": 1, "colour": "#ffffff"}
    expect response with
      status 201,
      body {"id": any id where id > 0 and id not in issued, "balance": 0, "reference": reference}
  }
  when y    -> {
    expect response within 50ms with
      status 404,
      body {"error": "not_found", "detail": "there is no such canvas"}
  }
}
"##;
        assert_eq!(fmt(src), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn a_condition_too_long_for_its_value_goes_below_it() {
        let src = "action a() {\ndo http GET \"/\" to s.api\nexpect response with status 201, body {\"id\": any id where id > 0 and id not in issued and id not in retired and id not in reserved and id not in held_elsewhere, \"total\": any total where total == sum(item[\"quantity\"] * item[\"unit_price\"] for each item in items)}\n}\n";
        let want = r#"action a() {
  do http GET "/" to s.api
  expect response with
    status 201,
    body {
      "id": any id
        where id > 0
        and id not in issued
        and id not in retired
        and id not in reserved
        and id not in held_elsewhere,
      "total": any total
        where total == sum(item["quantity"] * item["unit_price"] for each item in items),
    }
}
"#;
        assert_eq!(fmt(src), want);
        assert_eq!(fmt(want), want);
    }

    #[test]
    fn a_value_still_too_long_breaks_in_turn() {
        let src = "action a() {\n  do http POST \"/transfers\" to accounts.api with body {\"from\": source, \"to\": target, \"amount\": amount, \"reference\": reference, \"memo\": memo, \"currency\": currency}\n}\n";
        let want = r#"action a() {
  do http POST "/transfers" to accounts.api with
    body {
      "from": source,
      "to": target,
      "amount": amount,
      "reference": reference,
      "memo": memo,
      "currency": currency,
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
    fn events_close_and_for_each_blocks() {
        let src = "action a(s from subs) {\n  do graphql close  s\n  afterwards s not in listening\n}\n\naction b() {\n  do http GET \"/\" to s.api\n  expect response with status 200\n  for each s in listening if listening[s] == 1 {\n  expect event on s within 100ms with data {\"a\": 1}\n  expect end on s }\n}\n";
        assert_eq!(
            fmt(src),
            "action a(s from subs) {\n  do graphql close s\n  afterwards s not in listening\n}\n\naction b() {\n  do http GET \"/\" to s.api\n  expect response with status 200\n  for each s in listening if listening[s] == 1 {\n    expect event on s within 100ms with data {\"a\": 1}\n    expect end on s\n  }\n}\n"
        );
        assert_eq!(
            fmt("action a(s from subs) {\n  do graphql   disconnect s\n}\n"),
            "action a(s from subs) {\n  do graphql disconnect s\n}\n"
        );
    }
}
