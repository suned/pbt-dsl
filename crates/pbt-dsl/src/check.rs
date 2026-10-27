//! Checks a parsed specification before anything runs, and turns it into a `Program` the interpreter runs.
//!
//! It resolves names, infers types (there are no type annotations), checks expectations against the
//! protocol's fields, checks the shape of each action, and translates `afterwards` postconditions into
//! updates (ADR 0012, "State after an action").

use std::collections::BTreeMap;

use crate::diag::Diagnostic;
use crate::format;
use crate::pattern;
use crate::protocol::{self, FieldType};
use crate::random::Alt;
use crate::syntax::*;

/// A checked specification.
#[derive(Debug, Clone)]
pub struct Program {
    pub service: ServiceConfig,
    /// The service's one port (one is supported for now).
    pub port: String,
    pub states: Vec<(String, Expr)>,
    pub randoms: Vec<RandomDef>,
    pub actions: Vec<ActionDef>,
}

/// How to set up and start the service (ADR 0013).
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceConfig {
    pub name: String,
    /// An image reference, by digest or by tag.
    pub image: String,
    /// Local directories added to the image: each directory, relative to the specification, and where it
    /// appears in the service's filesystem.
    pub layers: Vec<(String, String)>,
    pub workdir: Option<String>,
    pub command: Option<Vec<Template>>,
    pub env: Vec<(String, Template)>,
    pub ports: Vec<(String, u16)>,
    pub ready_timeout: std::time::Duration,
}

/// A string in `command` or `env`, which may refer to ports by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Template(pub Vec<TemplatePart>);

#[derive(Debug, Clone, PartialEq)]
pub enum TemplatePart {
    Lit(String),
    Port(String),
}

impl Template {
    /// The string with each port replaced by its number in `ports`.
    pub fn render(&self, ports: &BTreeMap<String, u16>) -> String {
        self.0
            .iter()
            .map(|p| match p {
                TemplatePart::Lit(s) => s.clone(),
                TemplatePart::Port(name) => ports[name].to_string(),
            })
            .collect()
    }

    fn mentions_port(&self) -> bool {
        self.0.iter().any(|p| matches!(p, TemplatePart::Port(_)))
    }
}

impl ServiceConfig {
    /// The declared port numbers, by name.
    pub fn port_numbers(&self) -> BTreeMap<String, u16> {
        self.ports.iter().cloned().collect()
    }

    /// The command with the given port numbers, if the specification sets one.
    pub fn command(&self, ports: &BTreeMap<String, u16>) -> Option<Vec<String>> {
        self.command
            .as_ref()
            .map(|c| c.iter().map(|t| t.render(ports)).collect())
    }

    /// The environment variables the specification sets, with the given port numbers.
    pub fn env(&self, ports: &BTreeMap<String, u16>) -> Vec<(String, String)> {
        self.env
            .iter()
            .map(|(n, t)| (n.clone(), t.render(ports)))
            .collect()
    }

    /// Whether `command` or `env` refer to a port, so that the port number can be chosen at run time.
    pub fn mentions_ports(&self) -> bool {
        self.command.iter().flatten().any(Template::mentions_port)
            || self.env.iter().any(|(_, t)| t.mentions_port())
    }
}

#[derive(Debug, Clone)]
pub struct RandomDef {
    pub alts: Vec<Alt>,
}

#[derive(Debug, Clone)]
pub struct ActionDef {
    pub name: String,
    pub invariant: bool,
    /// Each argument's name and the index of the `random` definition it is drawn from.
    pub params: Vec<(String, usize)>,
    pub request: HttpRequest,
    pub rules: Vec<Rule>,
    pub updates: Vec<Update>,
}

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub path: Expr,
    pub body: Option<Expr>,
    pub port: String,
}

/// One expectation, with the condition that selects it (`None` for `otherwise` or a single `expect`).
#[derive(Debug, Clone)]
pub struct Rule {
    pub when: Option<Expr>,
    pub fields: Vec<(String, Expr)>,
}

/// The update an `afterwards` postcondition determines.
#[derive(Debug, Clone)]
pub enum Update {
    /// `x = e`
    Set(String, Expr),
    /// `x[k] = e`
    Put(String, Expr, Expr),
    /// `k not in x`
    Remove(String, Expr),
}

/// How long a service may take to accept connections when `ready_timeout` is not set (ADR 0013).
pub const DEFAULT_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub fn check(file: &File) -> Result<Program, Vec<Diagnostic>> {
    let mut c = Checker::default();
    let program = c.file(file);
    if c.errors.is_empty() {
        Ok(program)
    } else {
        c.errors.sort_by_key(|d| d.span.start);
        Err(c.errors)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Ty {
    Text,
    Num,
    Bool,
    Map(Box<Ty>, Box<Ty>),
    Var(usize),
}

#[derive(Default)]
struct Checker {
    errors: Vec<Diagnostic>,
    vars: Vec<Option<Ty>>,
    states: BTreeMap<String, Ty>,
    randoms: BTreeMap<String, usize>,
    ports: Vec<String>,
}

/// What names an expression may use.
struct Scope<'a> {
    params: &'a BTreeMap<String, Ty>,
    states: bool,
    /// Why state cannot be used here, when it cannot.
    context: &'a str,
}

impl Checker {
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.errors.push(Diagnostic::new(span, message));
    }

    fn fresh(&mut self) -> Ty {
        self.vars.push(None);
        Ty::Var(self.vars.len() - 1)
    }

    fn resolve(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Var(v) => match &self.vars[*v] {
                Some(t) => self.resolve(t),
                None => ty.clone(),
            },
            Ty::Map(k, v) => Ty::Map(Box::new(self.resolve(k)), Box::new(self.resolve(v))),
            _ => ty.clone(),
        }
    }

    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.resolve(a), self.resolve(b));
        match (&a, &b) {
            (Ty::Var(x), Ty::Var(y)) if x == y => true,
            (Ty::Var(x), other) | (other, Ty::Var(x)) => {
                self.vars[*x] = Some(other.clone());
                true
            }
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => self.unify(k1, k2) && self.unify(v1, v2),
            _ => a == b,
        }
    }

    fn describe(&self, ty: &Ty) -> String {
        match self.resolve(ty) {
            Ty::Text => "text".into(),
            Ty::Num => "a number".into(),
            Ty::Bool => "a condition".into(),
            Ty::Map(..) => "a map".into(),
            Ty::Var(_) => "a value".into(),
        }
    }

    fn file(&mut self, file: &File) -> Program {
        let mut service: Option<(ServiceConfig, Span)> = None;
        let mut port: Option<String> = None;
        let mut seen: BTreeMap<String, &'static str> = BTreeMap::new();
        let mut declare = |c: &mut Checker, name: &Ident, what: &'static str| {
            if let Some(prev) = seen.get(&name.name) {
                c.error(
                    name.span.clone(),
                    format!("`{}` is already defined as {prev}", name.name),
                );
            } else {
                seen.insert(name.name.clone(), what);
            }
        };

        // Declarations first, so that order in the file does not matter.
        for item in &file.items {
            match &item.kind {
                ItemKind::Service { name, entries, .. } => {
                    if service.is_some() {
                        self.error(
                            name.span.clone(),
                            "a specification describes one service; this is a second `service`",
                        );
                        continue;
                    }
                    for e in entries {
                        if let EntryKind::Port { name, .. } = &e.kind {
                            declare(self, name, "a port");
                        }
                    }
                    let config = self.service(name, entries);
                    port = self.ports.first().cloned();
                    service = Some((config, name.span.clone()));
                }
                ItemKind::State { name, .. } => {
                    declare(self, name, "a state");
                    let ty = self.fresh();
                    self.states.insert(name.name.clone(), ty);
                }
                ItemKind::Random { name, .. } => {
                    declare(self, name, "a `random` definition");
                    let i = self.randoms.len();
                    self.randoms.insert(name.name.clone(), i);
                }
                ItemKind::Action { name, .. } => declare(self, name, "an action"),
                ItemKind::Invariant { name, .. } => declare(self, name, "an invariant"),
            }
        }

        let mut states = Vec::new();
        let mut randoms = Vec::new();
        let mut actions = Vec::new();
        for item in &file.items {
            match &item.kind {
                ItemKind::Service { .. } => {}
                ItemKind::State { name, init } => {
                    let scope = Scope {
                        params: &BTreeMap::new(),
                        states: false,
                        context: "a state's starting value",
                    };
                    let ty = self.infer(init, &scope);
                    let declared = self.states[&name.name].clone();
                    self.unify(&declared, &ty);
                    states.push((name.name.clone(), init.clone()));
                }
                ItemKind::Random { name, sources } => {
                    randoms.push(self.random(name, sources));
                }
                ItemKind::Action { name, params, body } => {
                    if let Some(a) = self.action(name, params, body, false) {
                        actions.push(a);
                    }
                }
                ItemKind::Invariant { name, body } => {
                    if let Some(a) = self.action(name, &[], body, true) {
                        actions.push(a);
                    }
                }
            }
        }

        let (service, service_span) = service.unwrap_or_else(|| {
            self.error(
                0..0,
                "a specification needs a `service` block, such as `service my_service { image = \"…\" port api = 8080 }`",
            );
            let empty = ServiceConfig {
                name: String::new(),
                image: String::new(),
                layers: Vec::new(),
                workdir: None,
                command: None,
                env: Vec::new(),
                ports: Vec::new(),
                ready_timeout: DEFAULT_READY_TIMEOUT,
            };
            (empty, 0..0)
        });
        let port = port.unwrap_or_else(|| {
            if !actions.is_empty() {
                self.error(
                    service_span,
                    format!(
                        "`{}` declares no port, so its actions cannot send requests; add `port <name> = <number>`",
                        service.name
                    ),
                );
            }
            String::new()
        });
        Program {
            service,
            port,
            states,
            randoms,
            actions,
        }
    }

    /// Checks a `service` block and collects the service's setup.
    fn service(&mut self, name: &Ident, entries: &[ServiceEntry]) -> ServiceConfig {
        let mut config = ServiceConfig {
            name: name.name.clone(),
            image: String::new(),
            layers: Vec::new(),
            workdir: None,
            command: None,
            env: Vec::new(),
            ports: Vec::new(),
            ready_timeout: DEFAULT_READY_TIMEOUT,
        };
        // Ports first, so that `command` and `env` can refer to them wherever they are written.
        for e in entries {
            if let EntryKind::Port { name: port, number } = &e.kind {
                // Declared even when its number is wrong, so that its uses are not reported as well.
                self.ports.push(port.name.clone());
                let n = match number.kind {
                    ExprKind::Num(n) if (1..=65535).contains(&n) => n as u16,
                    ExprKind::Num(_) => {
                        self.error(number.span.clone(), "a port number is between 1 and 65535");
                        continue;
                    }
                    _ => {
                        self.error(
                            number.span.clone(),
                            format!(
                                "`port {}` needs a number, such as `port {} = 8080`",
                                port.name, port.name
                            ),
                        );
                        continue;
                    }
                };
                if !config.ports.is_empty() {
                    self.error(
                        port.span.clone(),
                        "only one port per service is supported for now",
                    );
                }
                config.ports.push((port.name.clone(), n));
            }
        }
        let mut seen: Vec<&str> = Vec::new();
        let mut env_names: Vec<&str> = Vec::new();
        for e in entries {
            let word = e.kind.word();
            if !matches!(
                e.kind,
                EntryKind::Layer { .. } | EntryKind::Env { .. } | EntryKind::Port { .. }
            ) {
                if seen.contains(&word) {
                    self.error(
                        e.span.clone(),
                        format!("there is already a `{word}` in this service"),
                    );
                    continue;
                }
                seen.push(word);
            }
            match &e.kind {
                EntryKind::Image(v) => {
                    if let Some(image) = self.literal(v, "the image", "\"python:3.12-alpine\"") {
                        if image.is_empty() {
                            self.error(v.span.clone(), "the image cannot be empty");
                        }
                        config.image = image;
                    }
                }
                EntryKind::Layer { dir, at } => {
                    let dir = self.literal(dir, "a layer's directory", "\".\"");
                    let path = self.literal(at, "where a layer appears", "\"/app\"");
                    if let Some(p) = &path
                        && !p.starts_with('/')
                    {
                        self.error(at.span.clone(), "where a layer appears must be an absolute path, such as \"/app\"");
                    }
                    if let (Some(d), Some(p)) = (dir, path) {
                        config.layers.push((d, p));
                    }
                }
                EntryKind::Workdir(v) => {
                    config.workdir = self.literal(v, "`workdir`", "\"/app\"");
                }
                EntryKind::Command(v) => match &v.kind {
                    ExprKind::List(items) if !items.is_empty() => {
                        let parts: Vec<Template> =
                            items.iter().filter_map(|i| self.template(i)).collect();
                        if parts.len() == items.len() {
                            config.command = Some(parts);
                        }
                    }
                    _ => self.error(
                        v.span.clone(),
                        "`command` is a list of strings, such as [\"./server\", \"--port\", \"{api}\"]",
                    ),
                },
                EntryKind::Env { name, value } => {
                    if env_names.contains(&name.name.as_str()) {
                        self.error(name.span.clone(), format!("`{}` is already set", name.name));
                        continue;
                    }
                    env_names.push(&name.name);
                    if let Some(t) = self.template(value) {
                        config.env.push((name.name.clone(), t));
                    }
                }
                EntryKind::Port { .. } => {}
                EntryKind::ReadyTimeout(v) => match v.kind {
                    ExprKind::Duration(n, unit) => {
                        config.ready_timeout = std::time::Duration::from_millis(n * unit.millis());
                    }
                    _ => self.error(v.span.clone(), "`ready_timeout` is a duration, such as `10s`"),
                },
            }
        }
        if config.image.is_empty() && !seen.contains(&"image") {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` needs an `image`, such as `image = \"python:3.12-alpine\"`",
                    name.name
                ),
            );
        }
        config
    }

    /// A plain string, without `{…}`.
    fn literal(&mut self, e: &Expr, what: &str, example: &str) -> Option<String> {
        match &e.kind {
            ExprKind::Str(parts) if parts.iter().all(|p| matches!(p, StrPart::Lit(_))) => Some(
                parts
                    .iter()
                    .map(|p| match p {
                        StrPart::Lit(s) => s.as_str(),
                        StrPart::Interp(_) => unreachable!(),
                    })
                    .collect(),
            ),
            ExprKind::Str(_) => {
                self.error(e.span.clone(), format!("`{{…}}` cannot be used in {what}"));
                None
            }
            _ => {
                self.error(
                    e.span.clone(),
                    format!("{what} must be a string, such as {example}"),
                );
                None
            }
        }
    }

    /// A string in `command` or `env`, whose `{…}` parts may only name ports.
    fn template(&mut self, e: &Expr) -> Option<Template> {
        let ExprKind::Str(parts) = &e.kind else {
            self.error(e.span.clone(), "expected a string");
            return None;
        };
        let mut out = Vec::new();
        let mut ok = true;
        for p in parts {
            match p {
                StrPart::Lit(s) => out.push(TemplatePart::Lit(s.clone())),
                StrPart::Interp(inner) => match &inner.kind {
                    ExprKind::Name(n) if self.ports.contains(n) => {
                        out.push(TemplatePart::Port(n.clone()))
                    }
                    ExprKind::Name(n) => {
                        let known = self
                            .ports
                            .iter()
                            .map(|p| format!("`{p}`"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let hint = if known.is_empty() {
                            "the service declares no ports".to_string()
                        } else {
                            format!("the service's ports are {known}")
                        };
                        self.error(
                            inner.span.clone(),
                            format!("`{n}` is not a port of the service; {hint}"),
                        );
                        ok = false;
                    }
                    _ => {
                        self.error(
                            inner.span.clone(),
                            "only a port name can be used inside `{…}` here, such as `{api}`",
                        );
                        ok = false;
                    }
                },
            }
        }
        ok.then_some(Template(out))
    }

    fn random(&mut self, name: &Ident, sources: &[Source]) -> RandomDef {
        let mut alts = Vec::new();
        for s in sources {
            match &s.kind {
                SourceKind::Earlier(of) => match self.randoms.get(&of.name) {
                    Some(&i) => alts.push(Alt::Earlier(i)),
                    None => {
                        let msg = if self.states.contains_key(&of.name) {
                            format!(
                                "`{}` is a state; `earlier` takes a `random` definition",
                                of.name
                            )
                        } else {
                            format!("`{}` is not a `random` definition", of.name)
                        };
                        self.error(of.span.clone(), msg);
                    }
                },
                SourceKind::Text => alts.push(Alt::Text),
                SourceKind::Matching(re, span) => match pattern::parse(re) {
                    Ok(node) => alts.push(Alt::Matching(node)),
                    Err(e) => {
                        let at = span.start + e.at;
                        self.error(at..at + e.len.max(1), e.message);
                    }
                },
            }
        }
        if sources
            .iter()
            .all(|s| matches!(s.kind, SourceKind::Earlier(_)))
        {
            self.error(
                name.span.clone(),
                format!(
                    "`{}` only draws earlier values, so it has nothing to draw first; add an alternative such as `or text`",
                    name.name
                ),
            );
        }
        RandomDef { alts }
    }

    fn action(
        &mut self,
        name: &Ident,
        params: &[Param],
        body: &Block,
        invariant: bool,
    ) -> Option<ActionDef> {
        let errors_before = self.errors.len();
        let mut param_types = BTreeMap::new();
        let mut checked_params = Vec::new();
        for p in params {
            if param_types.contains_key(&p.name.name) {
                self.error(
                    p.name.span.clone(),
                    format!(
                        "`{}` is already an argument of `{}`",
                        p.name.name, name.name
                    ),
                );
            } else if self.states.contains_key(&p.name.name)
                || self.randoms.contains_key(&p.name.name)
            {
                self.error(
                    p.name.span.clone(),
                    format!(
                        "`{}` is already defined; choose another argument name",
                        p.name.name
                    ),
                );
            }
            match self.randoms.get(&p.from.name) {
                Some(&i) => checked_params.push((p.name.name.clone(), i)),
                None => {
                    let msg = if self.states.contains_key(&p.from.name) {
                        format!(
                            "`{}` is a state; arguments are drawn from `random` definitions",
                            p.from.name
                        )
                    } else {
                        format!("`{}` is not a `random` definition", p.from.name)
                    };
                    self.error(p.from.span.clone(), msg);
                }
            }
            // Every `random` definition draws text in version 1.
            param_types.insert(p.name.name.clone(), Ty::Text);
        }
        let scope = Scope {
            params: &param_types,
            states: true,
            context: "",
        };

        let what = if invariant {
            "an invariant"
        } else {
            "an action"
        };
        let mut request = None;
        let mut rules: Vec<(Option<&Expr>, &Expect, Span)> = Vec::new();
        let mut single_expect = false;
        let mut otherwise = false;
        let mut updates = Vec::new();
        let mut update_lines: Vec<(String, Option<String>, Span)> = Vec::new();
        let mut in_afterwards = false;

        for stmt in &body.stmts {
            let span = stmt.span.clone();
            match &stmt.kind {
                StmtKind::Request(r) => {
                    if request.is_some() {
                        self.error(span, format!("{what} has exactly one `request`"));
                    } else if !rules.is_empty() || in_afterwards {
                        self.error(span, format!("the `request` comes first in {what}"));
                    } else {
                        let request_scope = Scope {
                            params: &param_types,
                            states: false,
                            context: "a request; version 1 builds requests from the action's arguments",
                        };
                        request = self.request(r, &request_scope);
                    }
                }
                StmtKind::Expect(_) | StmtKind::When(..) | StmtKind::Otherwise(_) => {
                    if in_afterwards {
                        self.error(
                            span.clone(),
                            "expectations come before the `afterwards` lines",
                        );
                    }
                    match &stmt.kind {
                        StmtKind::Expect(e) => {
                            if single_expect {
                                self.error(
                                    span.clone(),
                                    format!("{what} has one `expect`; combine the fields with `,`"),
                                );
                            } else if !rules.is_empty() {
                                self.error(
                                    span.clone(),
                                    "use either one `expect` or `when` rules with an `otherwise`, not both",
                                );
                            }
                            single_expect = true;
                            rules.push((None, e, span));
                        }
                        StmtKind::When(cond, e) => {
                            if single_expect {
                                self.error(
                                    span.clone(),
                                    "use either one `expect` or `when` rules with an `otherwise`, not both",
                                );
                            } else if otherwise {
                                self.error(span.clone(), "`otherwise` must be the last rule");
                            }
                            rules.push((Some(cond), e, span));
                        }
                        StmtKind::Otherwise(e) => {
                            if single_expect || rules.is_empty() {
                                self.error(
                                    span.clone(),
                                    "`otherwise` needs `when` rules before it; without them, write a plain `expect`",
                                );
                            } else if otherwise {
                                self.error(span.clone(), "there is already an `otherwise` rule");
                            }
                            otherwise = true;
                            rules.push((None, e, span));
                        }
                        _ => unreachable!(),
                    }
                }
                StmtKind::Afterwards(e) => {
                    in_afterwards = true;
                    if invariant {
                        self.error(
                            span,
                            "an invariant observes the service without changing it, so it has no `afterwards`",
                        );
                        continue;
                    }
                    if let Some(u) = self.afterwards(e, &scope) {
                        let (state, key) = match &u {
                            Update::Set(x, _) => (x.clone(), None),
                            Update::Put(x, k, _) | Update::Remove(x, k) => {
                                (x.clone(), Some(format::expr(k)))
                            }
                        };
                        if update_lines.iter().any(|(s, k, _)| {
                            *s == state && (k.is_none() || key.is_none() || *k == key)
                        }) {
                            self.error(
                                span.clone(),
                                format!(
                                    "this contradicts an earlier `afterwards` line about `{state}`: each part of the state can be stated once"
                                ),
                            );
                        }
                        update_lines.push((state, key, span));
                        updates.push(u);
                    }
                }
            }
        }

        if request.is_none()
            && !body
                .stmts
                .iter()
                .any(|s| matches!(s.kind, StmtKind::Request(_)))
        {
            self.error(
                name.span.clone(),
                format!("`{}` has no `request`; {what} starts with one, such as `request http GET \"/\" on api`", name.name),
            );
        }
        if rules.is_empty() {
            self.error(
                name.span.clone(),
                format!("`{}` has no expectation; add an `expect` line", name.name),
            );
        } else if !single_expect && !otherwise {
            let last = rules.last().expect("rules").2.clone();
            self.error(
                last,
                "the `when` rules need an `otherwise` rule at the end, for the cases no `when` covers",
            );
        }

        // Version 1 has only `http`; the parser rejects other protocols.
        let protocol = "http";
        let mut checked_rules = Vec::new();
        for (cond, expect, _) in &rules {
            if let Some(cond) = cond {
                let ty = self.infer(cond, &scope);
                if !self.unify(&ty, &Ty::Bool) {
                    let found = self.describe(&ty);
                    self.error(
                        cond.span.clone(),
                        format!("a `when` condition must be true or false; this is {found}"),
                    );
                }
            }
            let fields = self.expect(protocol, expect, &scope);
            checked_rules.push(Rule {
                when: cond.cloned(),
                fields,
            });
        }

        if self.errors.len() > errors_before {
            return None;
        }
        Some(ActionDef {
            name: name.name.clone(),
            invariant,
            params: checked_params,
            request: request?,
            rules: checked_rules,
            updates,
        })
    }

    fn request(&mut self, r: &Request, scope: &Scope) -> Option<HttpRequest> {
        if !self.ports.contains(&r.port.name) {
            let known = self
                .ports
                .iter()
                .map(|p| format!("`{p}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let hint = if known.is_empty() {
                "the service declares no ports".to_string()
            } else {
                format!("the service's ports are {known}")
            };
            self.error(
                r.port.span.clone(),
                format!("`{}` is not a port of the service; {hint}", r.port.name),
            );
        }
        let RequestForm::Http { method, path, body } = &r.form;
        if !matches!(path.kind, ExprKind::Str(_)) {
            self.error(
                path.span.clone(),
                "the path must be a string, such as \"/kv/{key}\"",
            );
        }
        self.infer(path, scope);
        if let Some(b) = body {
            self.infer(b, scope);
        }
        Some(HttpRequest {
            method: method.name.clone(),
            path: path.clone(),
            body: body.clone(),
            port: r.port.name.clone(),
        })
    }

    fn expect(&mut self, protocol: &str, expect: &Expect, scope: &Scope) -> Vec<(String, Expr)> {
        let fields = protocol::fields(protocol);
        let mut out: Vec<(String, Expr)> = Vec::new();
        for (field, value) in &expect.fields {
            let ty = self.infer(value, scope);
            if out.iter().any(|(f, _)| *f == field.name) {
                self.error(
                    field.span.clone(),
                    format!("`{}` is expected twice", field.name),
                );
                continue;
            }
            let Some((_, field_ty)) = fields.iter().find(|(f, _)| *f == field.name) else {
                let msg = if protocol::unsupported_fields(protocol).contains(&field.name.as_str()) {
                    format!("`{}` cannot be checked in version 1", field.name)
                } else {
                    let names = fields
                        .iter()
                        .map(|(f, _)| format!("`{f}`"))
                        .collect::<Vec<_>>()
                        .join(" and ");
                    format!(
                        "`{}` is not a field of an {protocol} response; its fields are {names}",
                        field.name
                    )
                };
                self.error(field.span.clone(), msg);
                continue;
            };
            let want = match field_ty {
                FieldType::Number => Ty::Num,
                FieldType::Text => Ty::Text,
            };
            if !self.unify(&ty, &want) {
                let (want, found) = (self.describe(&want), self.describe(&ty));
                self.error(
                    value.span.clone(),
                    format!("`{}` is {want}, but this is {found}", field.name),
                );
                continue;
            }
            out.push((field.name.clone(), value.clone()));
        }
        out
    }

    /// Checks an `afterwards` line and translates it into the update it determines.
    fn afterwards(&mut self, e: &Expr, scope: &Scope) -> Option<Update> {
        let state_name = |x: &Expr| match &x.kind {
            ExprKind::Name(n) => Some(n.clone()),
            _ => None,
        };
        let update = match &e.kind {
            ExprKind::Binary(BinOp::Eq, left, value) => match &left.kind {
                ExprKind::Name(x) => Some((
                    x.clone(),
                    left.span.clone(),
                    Update::Set(x.clone(), (**value).clone()),
                )),
                ExprKind::Index(m, k) => state_name(m).map(|x| {
                    (
                        x.clone(),
                        m.span.clone(),
                        Update::Put(x, (**k).clone(), (**value).clone()),
                    )
                }),
                _ => None,
            },
            ExprKind::Binary(BinOp::NotIn, k, m) => {
                state_name(m).map(|x| (x.clone(), m.span.clone(), Update::Remove(x, (**k).clone())))
            }
            ExprKind::Binary(BinOp::In, k, m) => {
                let (k, m) = (format::expr(k), format::expr(m));
                self.error(
                    e.span.clone(),
                    format!(
                        "`{k} in {m}` does not say which value `{k}` should have; write `{m}[{k}] = …`"
                    ),
                );
                return None;
            }
            _ => None,
        };
        let Some((state, span, update)) = update else {
            self.error(
                e.span.clone(),
                "this does not determine a single next state; an `afterwards` line must be `x = …`, `x[k] = …` or `k not in x`, where `x` is a state",
            );
            return None;
        };
        if !self.states.contains_key(&state) {
            self.error(
                span,
                format!("`{state}` is not a state; only state changes after an action"),
            );
            return None;
        }
        let ty = self.infer(e, scope);
        self.unify(&ty, &Ty::Bool);
        Some(update)
    }

    fn infer(&mut self, e: &Expr, scope: &Scope) -> Ty {
        match &e.kind {
            ExprKind::Num(_) => Ty::Num,
            ExprKind::List(_) => {
                self.error(
                    e.span.clone(),
                    "lists can only be used in a service's `command`",
                );
                self.fresh()
            }
            ExprKind::Duration(..) => {
                self.error(
                    e.span.clone(),
                    "durations can only be used for a service's `ready_timeout`",
                );
                self.fresh()
            }
            ExprKind::Str(parts) => {
                for p in parts {
                    if let StrPart::Interp(inner) = p {
                        self.infer(inner, scope);
                    }
                }
                Ty::Text
            }
            ExprKind::EmptyMap => {
                let (k, v) = (self.fresh(), self.fresh());
                Ty::Map(Box::new(k), Box::new(v))
            }
            ExprKind::Name(n) => {
                if let Some(t) = scope.params.get(n) {
                    return t.clone();
                }
                if let Some(t) = self.states.get(n) {
                    if scope.states {
                        return t.clone();
                    }
                    self.error(
                        e.span.clone(),
                        format!("`{n}` cannot be used in {}", scope.context),
                    );
                    return self.fresh();
                }
                let msg = if self.randoms.contains_key(n) {
                    format!(
                        "`{n}` is a `random` definition, not a value; draw from it with an argument such as `x from {n}`"
                    )
                } else {
                    format!("`{n}` is not defined")
                };
                self.error(e.span.clone(), msg);
                self.fresh()
            }
            ExprKind::Count(inner) => {
                let ty = self.infer(inner, scope);
                let map = Ty::Map(Box::new(self.fresh()), Box::new(self.fresh()));
                if !self.unify(&ty, &map) {
                    let found = self.describe(&ty);
                    self.error(
                        inner.span.clone(),
                        format!("`count` needs a map, but this is {found}"),
                    );
                }
                Ty::Num
            }
            ExprKind::Index(m, k) => {
                let mt = self.infer(m, scope);
                let kt = self.infer(k, scope);
                let (key, value) = (self.fresh(), self.fresh());
                let map = Ty::Map(Box::new(key.clone()), Box::new(value.clone()));
                if !self.unify(&mt, &map) {
                    let found = self.describe(&mt);
                    self.error(
                        m.span.clone(),
                        format!("only a map can be indexed, but this is {found}"),
                    );
                } else if !self.unify(&kt, &key) {
                    let (want, found) = (self.describe(&key), self.describe(&kt));
                    self.error(
                        k.span.clone(),
                        format!("this map's keys are {want}, but this is {found}"),
                    );
                }
                value
            }
            ExprKind::Not(inner) => {
                self.condition(inner, scope, "`not`");
                Ty::Bool
            }
            ExprKind::Binary(op, l, r) => {
                match op {
                    BinOp::And | BinOp::Or => {
                        let word = format!("`{}`", op.as_str());
                        self.condition(l, scope, &word);
                        self.condition(r, scope, &word);
                    }
                    BinOp::Eq | BinOp::Ne => {
                        let (lt, rt) = (self.infer(l, scope), self.infer(r, scope));
                        if !self.unify(&lt, &rt) {
                            let (a, b) = (self.describe(&lt), self.describe(&rt));
                            self.error(e.span.clone(), format!("cannot compare {a} with {b}"));
                        }
                    }
                    BinOp::In | BinOp::NotIn => {
                        let (lt, rt) = (self.infer(l, scope), self.infer(r, scope));
                        let key = self.fresh();
                        let map = Ty::Map(Box::new(key.clone()), Box::new(self.fresh()));
                        if !self.unify(&rt, &map) {
                            let found = self.describe(&rt);
                            self.error(
                                r.span.clone(),
                                format!(
                                    "`{}` needs a map on its right, but this is {found}",
                                    op.as_str()
                                ),
                            );
                        } else if !self.unify(&lt, &key) {
                            let (want, found) = (self.describe(&key), self.describe(&lt));
                            self.error(
                                l.span.clone(),
                                format!("this map's keys are {want}, but this is {found}"),
                            );
                        }
                    }
                }
                Ty::Bool
            }
        }
    }

    fn condition(&mut self, e: &Expr, scope: &Scope, word: &str) {
        let ty = self.infer(e, scope);
        if !self.unify(&ty, &Ty::Bool) {
            let found = self.describe(&ty);
            self.error(
                e.span.clone(),
                format!("{word} needs a condition, but this is {found}"),
            );
        }
    }
}
