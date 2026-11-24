//! Names for expressions (ADR 0054). `let <name> = <expression>` gives an expression a name, at the top
//! level or among an action's lines, and a name stands for its expression wherever it is used. Before the
//! checker sees a specification, every use is replaced by its expression, so the checker, the run and its
//! reports see the expression written out; the copy keeps the `let` line's spans, so a mistake inside a
//! name points there.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::Diagnostic;
use crate::syntax::*;

/// The operations a name may not take, though calls keep their names free (ADR 0040).
const OPERATIONS: &[&str] = &[
    "count",
    "seconds",
    "unix_seconds",
    "sum",
    "all",
    "json",
    "hmac_sha256",
];

/// `file` with every `let` removed and every use of a name replaced by its expression, and the mistakes
/// found on the way.
pub(crate) fn expand(file: &File) -> (File, Vec<Diagnostic>) {
    let mut x = Expander::default();
    x.declare_globals(file);
    x.expand_top_lets();
    let mut items = Vec::new();
    for item in &file.items {
        let kind = match &item.kind {
            ItemKind::Let { .. } => continue,
            ItemKind::State { name, init } => ItemKind::State {
                name: name.clone(),
                init: x.expr(init),
            },
            ItemKind::Action { name, params, body } => {
                x.binders_later = BTreeSet::new();
                block_binders(body, &mut x.binders_later);
                x.bound = params.iter().map(|p| p.name.name.clone()).collect();
                for p in params {
                    x.not_a_let(&p.name, "an argument");
                }
                ItemKind::Action {
                    name: name.clone(),
                    params: params.clone(),
                    body: x.block(body),
                }
            }
            ItemKind::Invariant {
                name,
                conditions,
                trailing,
            } => ItemKind::Invariant {
                name: name.clone(),
                conditions: conditions
                    .iter()
                    .map(|c| Condition {
                        comments: c.comments.clone(),
                        expr: x.expr(&c.expr),
                    })
                    .collect(),
                trailing: trailing.clone(),
            },
            other => other.clone(),
        };
        items.push(Item {
            comments: item.comments.clone(),
            kind,
            span: item.span.clone(),
        });
    }
    for (name, top) in &x.top {
        if !top.used {
            x.errors.push(unused(&top.ident, name));
        }
    }
    let file = File {
        items,
        trailing: file.trailing.clone(),
    };
    (file, x.errors)
}

fn unused(ident: &Ident, name: &str) -> Diagnostic {
    Diagnostic::new(
        ident.span.clone(),
        format!("`{name}` is never used; remove the `let`, or use the name"),
    )
}

struct TopLet {
    ident: Ident,
    value: Expr,
    /// The expression with the names it uses replaced, once known.
    expanded: Option<Expr>,
    used: bool,
}

struct LocalLet {
    ident: Ident,
    expanded: Expr,
    used: bool,
}

#[derive(Default)]
struct Expander {
    /// Names declared at the top level other than by `let`, and what they are.
    globals: BTreeMap<String, &'static str>,
    top: BTreeMap<String, TopLet>,
    /// The names of top-level `let`s being expanded, to find one that refers to itself.
    expanding: Vec<String>,
    /// The `let`s in scope in an action, innermost last.
    locals: Vec<LocalLet>,
    /// The names of `let`s declared later in the blocks being expanded, innermost last.
    pending: Vec<BTreeSet<String>>,
    /// The names an action binds before the line being expanded: its arguments, the names its lines
    /// bind with `any` and `new`, and the element of each `for each` around it.
    bound: Vec<String>,
    /// Every name the action being expanded binds anywhere.
    binders_later: BTreeSet<String>,
    /// The names `for each` binds inside the expression being expanded.
    inner: Vec<String>,
    /// Whether the expression being expanded is a top-level `let`'s.
    in_top: bool,
    /// Whether the expression being expanded is a `let`'s in an action.
    in_local: bool,
    errors: Vec<Diagnostic>,
}

impl Expander {
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.errors.push(Diagnostic::new(span, message));
    }

    fn declare_globals(&mut self, file: &File) {
        self.globals.insert(NOW.into(), "the built-in state");
        for op in OPERATIONS {
            self.globals.insert((*op).into(), "a built-in operation");
        }
        for item in &file.items {
            let (name, what) = match &item.kind {
                ItemKind::State { name, .. } => (name, "a state"),
                ItemKind::Random { name, .. } => (name, "a `random` definition"),
                ItemKind::Dependency(d) => (&d.name, "a dependency"),
                ItemKind::Action { name, .. } => (name, "an action"),
                ItemKind::Invariant { name, .. } => (name, "an invariant"),
                ItemKind::Service { entries, .. } => {
                    for e in entries {
                        if let EntryKind::Setting(s) = &e.kind {
                            self.globals.insert(s.name.clone(), "a setting");
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            self.globals.insert(name.name.clone(), what);
        }
        for item in &file.items {
            if let ItemKind::Let { name, value } = &item.kind {
                if let Some(what) = self.globals.get(&name.name) {
                    let what = *what;
                    self.error(
                        name.span.clone(),
                        format!("`{}` is already defined as {what}", name.name),
                    );
                } else if self.top.contains_key(&name.name) {
                    self.error(
                        name.span.clone(),
                        format!("`{}` is already defined by a `let`", name.name),
                    );
                } else {
                    self.value_is_not_a_pattern(value);
                    self.top.insert(
                        name.name.clone(),
                        TopLet {
                            ident: name.clone(),
                            value: value.clone(),
                            expanded: None,
                            used: false,
                        },
                    );
                }
            }
        }
    }

    fn expand_top_lets(&mut self) {
        let names: Vec<String> = self.top.keys().cloned().collect();
        for name in names {
            self.top_value(&name);
        }
    }

    /// The expression a top-level `let` stands for, with the names it uses replaced.
    fn top_value(&mut self, name: &str) -> Expr {
        if let Some(e) = &self.top[name].expanded {
            return e.clone();
        }
        let ident = self.top[name].ident.clone();
        if let Some(at) = self.expanding.iter().position(|n| n == name) {
            let through = self.expanding[at..].join("` → `");
            self.error(
                ident.span.clone(),
                format!("`{name}` refers to itself, through `{through}` → `{name}`"),
            );
            return self.top[name].value.clone();
        }
        self.expanding.push(name.to_string());
        let value = self.top[name].value.clone();
        let (in_top, inner) = (self.in_top, std::mem::take(&mut self.inner));
        self.in_top = true;
        let expanded = self.expr(&value);
        self.in_top = in_top;
        self.inner = inner;
        self.expanding.pop();
        self.top.get_mut(name).unwrap().expanded = Some(expanded.clone());
        expanded
    }

    /// A name cannot be the name of a `let` in scope: `any`, `new`, `for each` and arguments bind names of
    /// their own (ADR 0054).
    fn not_a_let(&mut self, id: &Ident, what: &str) {
        if self.locals.iter().any(|l| l.ident.name == id.name) || self.top.contains_key(&id.name) {
            self.error(
                id.span.clone(),
                format!(
                    "`{}` is already defined by a `let`; {what} needs a name of its own",
                    id.name
                ),
            );
        }
    }

    /// A name stands for a value: its expression has no `...`, `any` or `new`, which only patterns have
    /// (ADR 0054).
    fn value_is_not_a_pattern(&mut self, e: &Expr) {
        let mut found: Vec<(Span, &'static str)> = Vec::new();
        pattern_parts(e, &mut found);
        for (span, what) in found {
            self.error(
                span,
                format!("a `let` names a value, and {what} belongs in a pattern; write the pattern where it is expected"),
            );
        }
    }

    fn block(&mut self, b: &Block) -> Block {
        let declared: BTreeSet<String> = b
            .stmts
            .iter()
            .filter_map(|s| match &s.kind {
                StmtKind::Let(name, _) => Some(name.name.clone()),
                _ => None,
            })
            .collect();
        self.pending.push(declared);
        let (locals, bound) = (self.locals.len(), self.bound.len());
        let mut stmts = Vec::new();
        for stmt in &b.stmts {
            if let StmtKind::Let(name, value) = &stmt.kind {
                self.local_let(name, value);
                continue;
            }
            let kind = self.stmt(&stmt.kind);
            stmts.push(Stmt {
                comments: stmt.comments.clone(),
                kind,
                span: stmt.span.clone(),
            });
            let mut names = Vec::new();
            line_binders(&stmt.kind, &mut names);
            self.bound.extend(names.into_iter().map(|id| id.name));
        }
        for l in self.locals.drain(locals..).collect::<Vec<_>>() {
            if !l.used {
                self.errors.push(unused(&l.ident, &l.ident.name));
            }
        }
        self.bound.truncate(bound);
        self.pending.pop();
        Block {
            stmts,
            trailing: b.trailing.clone(),
        }
    }

    fn local_let(&mut self, name: &Ident, value: &Expr) {
        if let Some(set) = self.pending.last_mut() {
            set.remove(&name.name);
        }
        if let Some(what) = self.globals.get(&name.name) {
            let what = *what;
            self.error(
                name.span.clone(),
                format!("`{}` is already defined as {what}", name.name),
            );
        } else if self.top.contains_key(&name.name)
            || self.locals.iter().any(|l| l.ident.name == name.name)
        {
            self.error(
                name.span.clone(),
                format!("`{}` is already defined by a `let`", name.name),
            );
        } else if self.bound.contains(&name.name) {
            self.error(
                name.span.clone(),
                format!("`{}` is already defined in this action", name.name),
            );
        }
        self.value_is_not_a_pattern(value);
        self.in_local = true;
        let expanded = self.expr(value);
        self.in_local = false;
        self.locals.push(LocalLet {
            ident: name.clone(),
            expanded,
            used: false,
        });
    }

    fn stmt(&mut self, kind: &StmtKind) -> StmtKind {
        match kind {
            StmtKind::Request(r) => StmtKind::Request(Request {
                protocol: r.protocol.clone(),
                head: r
                    .head
                    .iter()
                    .map(|h| match h {
                        HeadArg::Word(w) => HeadArg::Word(w.clone()),
                        HeadArg::Expr(e) => HeadArg::Expr(self.expr(e)),
                    })
                    .collect(),
                service: r.service.clone(),
                port: r.port.clone(),
                with: self.fields(&r.with),
            }),
            StmtKind::Close(p, h, c) => StmtKind::Close(p.clone(), self.expr(h), *c),
            StmtKind::Advance(d) => StmtKind::Advance(self.expr(d)),
            StmtKind::Operation(op) => StmtKind::Operation(self.operation(op)),
            StmtKind::Expect(e) => StmtKind::Expect(self.expect(e)),
            StmtKind::Effect(e) => StmtKind::Effect(Box::new(self.effect(e))),
            StmtKind::When(cond, outcome) => StmtKind::When(self.expr(cond), self.outcome(outcome)),
            StmtKind::Otherwise(outcome) => StmtKind::Otherwise(self.outcome(outcome)),
            StmtKind::Afterwards(post) => StmtKind::Afterwards(self.post(post)),
            StmtKind::ForEach(each, block) => {
                let each = self.each(each);
                self.bound.push(each.name.name.clone());
                let block = self.block(block);
                self.bound.pop();
                StmtKind::ForEach(each, block)
            }
            StmtKind::Alternatives(blocks) => {
                StmtKind::Alternatives(blocks.iter().map(|b| self.block(b)).collect())
            }
            StmtKind::Let(..) => unreachable!("`let` lines are taken by `block`"),
        }
    }

    fn fields(&mut self, fields: &[(Ident, Expr)]) -> Vec<(Ident, Expr)> {
        fields
            .iter()
            .map(|(n, v)| (n.clone(), self.expr(v)))
            .collect()
    }

    fn opt(&mut self, e: &Option<Expr>) -> Option<Expr> {
        e.as_ref().map(|e| self.expr(e))
    }

    fn operation(&mut self, op: &Operation) -> Operation {
        Operation {
            imitation: op.imitation.clone(),
            name: op.name.clone(),
            head: op.head.iter().map(|e| self.expr(e)).collect(),
            place: op.place.clone(),
            with: self.fields(&op.with),
        }
    }

    fn expect(&mut self, e: &Expect) -> Expect {
        Expect {
            fields: self.fields(&e.fields),
            within: self.opt(&e.within),
            where_: self.opt(&e.where_),
        }
    }

    fn each(&mut self, each: &Each) -> Each {
        self.not_a_let(&each.name, "`for each`");
        let collection = self.expr(&each.collection);
        self.bound.push(each.name.name.clone());
        let filter = self.opt(&each.filter);
        self.bound.pop();
        Each {
            name: each.name.clone(),
            collection,
            filter,
        }
    }

    fn effect(&mut self, e: &Effect) -> Effect {
        let kind = match &e.kind {
            EffectKind::File {
                change,
                path,
                contents,
            } => EffectKind::File {
                change: *change,
                path: self.expr(path),
                contents: self.opt(contents),
            },
            EffectKind::Http {
                method,
                path,
                destination,
                from,
                fields,
                answered,
            } => EffectKind::Http {
                method: method.clone(),
                path: self.expr(path),
                destination: self.opt(destination),
                from: from.clone(),
                fields: self.fields(fields),
                answered: self.fields(answered),
            },
            EffectKind::Connection {
                destination,
                contents,
            } => EffectKind::Connection {
                destination: self.expr(destination),
                contents: self.opt(contents),
            },
            EffectKind::Event { handle, fields } => EffectKind::Event {
                handle: self.expr(handle),
                fields: self.fields(fields),
            },
            EffectKind::End { handle, fields } => EffectKind::End {
                handle: self.expr(handle),
                fields: self.fields(fields),
            },
            EffectKind::Dependency(op) => EffectKind::Dependency(Box::new(self.operation(op))),
        };
        let each = e.each.as_ref().map(|each| Box::new(self.each(each)));
        let within = self.opt(&e.within);
        let where_ = self.opt(&e.where_);
        // The block after an `eventually` line sees what the line binds (ADR 0052).
        let block = e.block.as_ref().map(|b| {
            let mut names = Vec::new();
            effect_binders(e, &mut names);
            let bound = self.bound.len();
            self.bound.extend(names.into_iter().map(|id| id.name));
            let b = self.block(b);
            self.bound.truncate(bound);
            b
        });
        Effect {
            kind,
            within,
            where_,
            each,
            eventually: e.eventually.clone(),
            block,
        }
    }

    fn outcome(&mut self, o: &Outcome) -> Outcome {
        match o {
            Outcome::Line(e) => Outcome::Line(self.expect(e)),
            Outcome::Block(b) => Outcome::Block(self.block(b)),
            Outcome::Alternatives(bs) => {
                Outcome::Alternatives(bs.iter().map(|b| self.block(b)).collect())
            }
        }
    }

    fn post(&mut self, p: &Post) -> Post {
        match p {
            Post::Becomes(t, v) => {
                self.target(t);
                Post::Becomes(self.expr(t), self.expr(v))
            }
            Post::BecomesEach(t, v, each) => {
                self.target(t);
                let each = self.each(each);
                self.bound.push(each.name.name.clone());
                let post = Post::BecomesEach(self.expr(t), self.expr(v), Box::new(each));
                self.bound.pop();
                post
            }
            Post::Fact(e) => {
                if let ExprKind::Binary(BinOp::In | BinOp::NotIn, _, collection) = &e.kind {
                    self.target(collection);
                }
                Post::Fact(self.expr(e))
            }
        }
    }

    /// An `afterwards` line starts with the state it changes, not with a name for it (ADR 0054).
    fn target(&mut self, t: &Expr) {
        let mut root = t;
        while let ExprKind::Index(inner, _) = &root.kind {
            root = inner;
        }
        if let ExprKind::Name(n) = &root.kind
            && self.is_let(n)
        {
            self.error(
                root.span.clone(),
                format!(
                    "an `afterwards` line starts with the state it changes, and `{n}` is a `let`; write the state, with the `let` in its keys if it helps"
                ),
            );
        }
    }

    fn is_let(&self, n: &str) -> bool {
        self.locals.iter().any(|l| l.ident.name == n) || self.top.contains_key(n)
    }

    /// `e` with every name for an expression replaced by its expression.
    fn expr(&mut self, e: &Expr) -> Expr {
        let kind = match &e.kind {
            ExprKind::Name(n) => return self.name(n, e),
            ExprKind::Str(parts) => ExprKind::Str(
                parts
                    .iter()
                    .map(|p| match p {
                        StrPart::Lit(s) => StrPart::Lit(s.clone()),
                        StrPart::Interp(x) => StrPart::Interp(self.expr(x)),
                    })
                    .collect(),
            ),
            ExprKind::Neg(x) => ExprKind::Neg(Box::new(self.expr(x))),
            ExprKind::Object {
                spread,
                fields,
                rest,
            } => ExprKind::Object {
                spread: spread.as_ref().map(|s| Box::new(self.expr(s))),
                fields: fields
                    .iter()
                    .map(|f| Field {
                        key: f.key.clone(),
                        key_span: f.key_span.clone(),
                        value: self.expr(&f.value),
                    })
                    .collect(),
                rest: *rest,
            },
            ExprKind::Any(id, cond) => {
                self.not_a_let(id, "`any`");
                self.inner.push(id.name.clone());
                let cond = cond.as_ref().map(|c| Box::new(self.expr(c)));
                self.inner.pop();
                ExprKind::Any(id.clone(), cond)
            }
            ExprKind::New(id) => {
                self.not_a_let(id, "`new`");
                ExprKind::New(id.clone())
            }
            ExprKind::Count(x) => ExprKind::Count(Box::new(self.expr(x))),
            ExprKind::Index(a, b) => {
                ExprKind::Index(Box::new(self.expr(a)), Box::new(self.expr(b)))
            }
            ExprKind::Not(x) => ExprKind::Not(Box::new(self.expr(x))),
            ExprKind::Binary(op, a, b) => {
                ExprKind::Binary(*op, Box::new(self.expr(a)), Box::new(self.expr(b)))
            }
            ExprKind::List { items, rest } => ExprKind::List {
                items: items.iter().map(|x| self.expr(x)).collect(),
                rest: *rest,
            },
            ExprKind::Convert(x, f) => ExprKind::Convert(Box::new(self.expr(x)), *f),
            ExprKind::All(b) => ExprKind::All(Box::new(self.binder(b))),
            ExprKind::Sum(b) => ExprKind::Sum(Box::new(self.binder(b))),
            ExprKind::Each(b) => ExprKind::Each(Box::new(self.binder(b))),
            ExprKind::Json(x) => ExprKind::Json(Box::new(self.expr(x))),
            ExprKind::HmacSha256(a, b) => {
                ExprKind::HmacSha256(Box::new(self.expr(a)), Box::new(self.expr(b)))
            }
            ExprKind::Raw { .. }
            | ExprKind::Num(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::EmptyMap
            | ExprKind::EmptySet
            | ExprKind::Duration(..)
            | ExprKind::Size(..)
            | ExprKind::Read(..) => e.kind.clone(),
        };
        Expr {
            kind,
            span: e.span.clone(),
        }
    }

    fn binder(&mut self, b: &Binder) -> Binder {
        self.not_a_let(&b.name, "`for each`");
        let collection = self.expr(&b.collection);
        self.inner.push(b.name.name.clone());
        let body = self.expr(&b.body);
        let filter = self.opt(&b.filter);
        self.inner.pop();
        Binder {
            body,
            name: b.name.clone(),
            collection,
            filter,
        }
    }

    /// A name: the expression of the `let` it names, or the name itself.
    fn name(&mut self, n: &str, e: &Expr) -> Expr {
        if self.inner.iter().any(|i| i == n) {
            return e.clone();
        }
        if let Some(l) = self.locals.iter_mut().rev().find(|l| l.ident.name == n) {
            l.used = true;
            return l.expanded.clone();
        }
        if self.top.contains_key(n) {
            self.top.get_mut(n).unwrap().used = true;
            return self.top_value(n);
        }
        if self.in_top {
            if !self.globals.contains_key(n) {
                self.error(
                    e.span.clone(),
                    format!(
                        "a `let` at the top level sees states, `random` definitions, `now` and other top-level names, and `{n}` is none of them; to use an action's names, write the `let` in the action"
                    ),
                );
            }
        } else if self.pending.iter().any(|p| p.contains(n)) {
            self.error(
                e.span.clone(),
                format!("`{n}` is used before its `let`; a name covers the lines after it"),
            );
        } else if self.in_local
            && !self.bound.iter().any(|b| b == n)
            && !self.globals.contains_key(n)
            && self.binders_later.contains(n)
        {
            self.error(
                e.span.clone(),
                format!("`{n}` is bound after this line; a `let` sees what is defined before it"),
            );
        }
        e.clone()
    }
}

/// The `...`, `any` and `new` in an expression, which only patterns have.
fn pattern_parts(e: &Expr, found: &mut Vec<(Span, &'static str)>) {
    let mut go = |x: &Expr| pattern_parts(x, found);
    match &e.kind {
        ExprKind::Any(..) => found.push((e.span.clone(), "`any`")),
        ExprKind::New(_) => found.push((e.span.clone(), "`new`")),
        ExprKind::Object {
            spread,
            fields,
            rest,
        } => {
            if let Some(s) = spread {
                go(s);
            }
            for f in fields {
                go(&f.value);
            }
            if *rest {
                found.push((e.span.clone(), "`...`"));
            }
        }
        ExprKind::List { items, rest } => {
            for x in items {
                go(x);
            }
            if *rest {
                found.push((e.span.clone(), "`...`"));
            }
        }
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Interp(x) = p {
                    go(x);
                }
            }
        }
        ExprKind::Neg(x)
        | ExprKind::Count(x)
        | ExprKind::Not(x)
        | ExprKind::Convert(x, _)
        | ExprKind::Json(x) => go(x),
        ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) | ExprKind::HmacSha256(a, b) => {
            go(a);
            go(b);
        }
        ExprKind::All(b) | ExprKind::Sum(b) | ExprKind::Each(b) => {
            go(&b.body);
            go(&b.collection);
            if let Some(f) = &b.filter {
                go(f);
            }
        }
        _ => {}
    }
}

/// The names `any` and `new` bind in an expression.
fn expr_binders(e: &Expr, out: &mut Vec<Ident>) {
    let mut go = |x: &Expr| expr_binders(x, out);
    match &e.kind {
        ExprKind::Any(id, _) | ExprKind::New(id) => out.push(id.clone()),
        ExprKind::Object { spread, fields, .. } => {
            if let Some(s) = spread {
                go(s);
            }
            for f in fields {
                go(&f.value);
            }
        }
        ExprKind::List { items, .. } => items.iter().for_each(go),
        ExprKind::Str(parts) => {
            for p in parts {
                if let StrPart::Interp(x) = p {
                    go(x);
                }
            }
        }
        _ => {}
    }
}

fn fields_binders(fields: &[(Ident, Expr)], out: &mut Vec<Ident>) {
    for (_, v) in fields {
        expr_binders(v, out);
    }
}

fn operation_binders(op: &Operation, out: &mut Vec<Ident>) {
    for h in &op.head {
        expr_binders(h, out);
    }
    fields_binders(&op.with, out);
}

fn effect_binders(e: &Effect, out: &mut Vec<Ident>) {
    match &e.kind {
        EffectKind::File { path, contents, .. } => {
            expr_binders(path, out);
            if let Some(c) = contents {
                expr_binders(c, out);
            }
        }
        EffectKind::Http {
            path,
            fields,
            answered,
            ..
        } => {
            expr_binders(path, out);
            fields_binders(fields, out);
            fields_binders(answered, out);
        }
        EffectKind::Connection { contents, .. } => {
            if let Some(c) = contents {
                expr_binders(c, out);
            }
        }
        EffectKind::Event { fields, .. } | EffectKind::End { fields, .. } => {
            fields_binders(fields, out);
        }
        EffectKind::Dependency(op) => operation_binders(op, out),
    }
}

/// The names a line binds for the lines after it in its block.
fn line_binders(kind: &StmtKind, out: &mut Vec<Ident>) {
    match kind {
        StmtKind::Request(r) => {
            for h in &r.head {
                if let HeadArg::Expr(e) = h {
                    expr_binders(e, out);
                }
            }
            fields_binders(&r.with, out);
        }
        StmtKind::Operation(op) => operation_binders(op, out),
        StmtKind::Expect(e) => fields_binders(&e.fields, out),
        StmtKind::Effect(e) => effect_binders(e, out),
        _ => {}
    }
}

/// Every name a block binds, at any depth.
fn block_binders(b: &Block, out: &mut BTreeSet<String>) {
    for stmt in &b.stmts {
        let mut names = Vec::new();
        line_binders(&stmt.kind, &mut names);
        out.extend(names.into_iter().map(|id| id.name));
        match &stmt.kind {
            StmtKind::When(_, o) | StmtKind::Otherwise(o) => match o {
                Outcome::Line(e) => {
                    let mut names = Vec::new();
                    fields_binders(&e.fields, &mut names);
                    out.extend(names.into_iter().map(|id| id.name));
                }
                Outcome::Block(b) => block_binders(b, out),
                Outcome::Alternatives(bs) => bs.iter().for_each(|b| block_binders(b, out)),
            },
            StmtKind::ForEach(each, b) => {
                out.insert(each.name.name.clone());
                block_binders(b, out);
            }
            StmtKind::Alternatives(bs) => bs.iter().for_each(|b| block_binders(b, out)),
            StmtKind::Effect(e) => {
                if let Some(b) = &e.block {
                    block_binders(b, out);
                }
            }
            _ => {}
        }
    }
}
