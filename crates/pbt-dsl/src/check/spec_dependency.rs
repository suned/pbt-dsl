//! Dependencies imitated from their own specification (ADR 0031): reading and checking the specification,
//! the values its user gives its settings, and what the user's specification may name of it.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use super::*;

/// What a specification may name of a dependency imitated from a specification: its ports, its states and
/// their types, and the methods of the requests its obligations send.
#[derive(Debug, Clone)]
pub(super) struct SpecInfo {
    /// Each port of each service reached over HTTP, as `SpecDef::ports` has them.
    pub ports: Vec<(String, String)>,
    pub states: BTreeMap<String, Ty>,
    pub sends: Vec<String>,
}

/// A dependency imitated from a specification, checked (ADR 0031).
#[derive(Debug)]
pub struct SpecDef {
    /// The file, as the `dependency` block names it.
    pub file: String,
    /// Its text, for reports that name its lines (ADR 0056).
    pub src: String,
    /// The dependency's specification, checked.
    pub program: Program,
    /// The value given to each of its settings. `{<service>.<port>}` in one stands for the port, written
    /// `<service>.<port>`, which the framework reads as where to send.
    pub settings: Vec<(String, String)>,
    /// Each port of each of its services reached over HTTP, a function's URL included (ADR 0061): the name
    /// the user's specification reaches it by, `<port>` when one service is reached over HTTP and
    /// `<service>.<port>` when several are, and the port as its own request lines name it,
    /// `<service>.<port>`.
    pub ports: Vec<(String, String)>,
    /// The test case's choices, while a step runs, from which the imitation draws (ADR 0031).
    pub live: Arc<Mutex<Option<pbt_runtime::Choices>>>,
}

/// A `random` definition's alternatives with the indices of the definitions they name moved by `by`, as
/// when a dependency's definitions are added after the user's own.
fn shift(alt: &mut Alt, by: usize) {
    match alt {
        Alt::Earlier(i) | Alt::Ref(i) | Alt::Invalid(i) => *i += by,
        Alt::Object { spread, fields } => {
            if let Some(i) = spread {
                *i += by;
            }
            for (_, alts) in fields {
                alts.iter_mut().for_each(|a| shift(a, by));
            }
        }
        Alt::List { element, .. } => shift(element, by),
        Alt::Text
        | Alt::TextLength(..)
        | Alt::Matching(..)
        | Alt::Integer(..)
        | Alt::Duration { .. }
        | Alt::OneOf(_)
        | Alt::Literal(_)
        | Alt::Absent => {}
    }
}

impl Checker {
    /// Checks a dependency imitated from the specification in `file` (ADR 0031): the specification itself,
    /// where it is reached, and a value for each of its settings. Its `random` definitions become the
    /// user's, as `<dependency>.<random>`.
    pub(super) fn spec_dependency(
        &mut self,
        d: &Dependency,
        file: &Expr,
        settings: &[SettingLine],
    ) -> Option<DependencyDef> {
        let name = &d.name;
        self.dependency_name(name);
        let path = self.literal(file, "the specification's file", "\"provider.pbt\"")?;
        let full = self.base.join(&path);
        let src = match std::fs::read_to_string(&full) {
            Ok(s) => s,
            Err(e) => {
                self.error(
                    file.span.clone(),
                    format!("`{path}` could not be read: {e}"),
                );
                return None;
            }
        };
        let mut nested = Checker {
            base: full.parent().map(Path::to_path_buf).unwrap_or_default(),
            as_dependency: true,
            ..Checker::default()
        };
        let program = match crate::parser::parse(&src) {
            Ok(parsed) => {
                let program = nested.file(&parsed);
                if nested.errors.is_empty() {
                    Some(program)
                } else {
                    nested.errors.sort_by_key(|d| d.span.start);
                    let shown = crate::diag::render(&path, &src, &nested.errors);
                    self.error(
                        file.span.clone(),
                        format!("`{path}`, the specification `{}` is imitated from, has mistakes:\n{shown}", name.name),
                    );
                    None
                }
            }
            Err(e) => {
                let shown = crate::diag::render(&path, &src, &[e]);
                self.error(
                    file.span.clone(),
                    format!(
                        "`{path}`, the specification `{}` is imitated from, has mistakes:\n{shown}",
                        name.name
                    ),
                );
                None
            }
        };
        // The framework places its ports, each at a host of its own under the dependency's (ADR 0062).
        if let Some(at) = &d.at {
            self.error(
                at.span.clone(),
                format!(
                    "the framework places a dependency imitated from a specification; leave out `at`, and reach it at `{{{}}}` or one of its ports (ADR 0062)",
                    name.name
                ),
            );
        }
        let (host, port, tls) = (
            format!("{}.imitated.test", name.name.replace('_', "-")),
            80,
            false,
        );
        let program = program?;
        // Every port of every service reached over HTTP: a server's ports and a function's URL (ADR 0061).
        let mut reached: Vec<(String, String)> = Vec::new();
        for s in &program.services {
            let url = s.lambda.as_ref().and_then(|l| l.url.clone());
            for p in s.ports.iter().map(|(p, _)| p.clone()).chain(url) {
                if !reached.contains(&(s.name.clone(), p.clone())) {
                    reached.push((s.name.clone(), p));
                }
            }
        }
        let services: BTreeSet<&str> = reached.iter().map(|(s, _)| s.as_str()).collect();
        let several = services.len() > 1;
        let ports: Vec<(String, String)> = reached
            .iter()
            .map(|(s, p)| {
                let entry = if several {
                    format!("{s}.{p}")
                } else {
                    p.clone()
                };
                (entry, format!("{s}.{p}"))
            })
            .collect();
        // A value for each setting it declares, and none for another.
        let mut values = Vec::new();
        for line in settings {
            if !program.setting_names.contains(&line.name.name) {
                let known = protocol::names(program.setting_names.iter().map(String::as_str));
                self.error(
                    line.name.span.clone(),
                    format!(
                        "`{}` is not a setting of `{path}`; its settings are {known}",
                        line.name.name
                    ),
                );
                continue;
            }
            if values
                .iter()
                .any(|(n, _): &(String, String)| *n == line.name.name)
            {
                self.error(
                    line.name.span.clone(),
                    format!("`{}` is already given", line.name.name),
                );
                continue;
            }
            if let Some(v) = self.setting_text(&line.value) {
                values.push((line.name.name.clone(), v));
            }
        }
        for s in &program.setting_names {
            if !values.iter().any(|(n, _)| n == s) {
                self.error(
                    name.span.clone(),
                    format!("`{path}` needs a value for its setting `{s}`, as in `{s} = \"…\"`"),
                );
            }
        }
        // What the user's specification may name of it.
        let states = nested
            .states
            .iter()
            .filter(|(n, _)| *n != NOW)
            .map(|(n, t)| (n.clone(), self.import(&nested, t)))
            .collect();
        let offset = self.random_types.len();
        for (i, def) in program.randoms.iter().enumerate() {
            let ty = self.import(&nested, &nested.random_types[i]);
            self.randoms
                .insert(format!("{}.{}", name.name, def.name), offset + i);
            self.random_types.push(ty);
            let mut alts = def.alts.clone();
            alts.iter_mut().for_each(|a| shift(a, offset));
            self.imported_randoms.push(RandomDef {
                name: format!("{}.{}", name.name, def.name),
                alts,
            });
        }
        let sends = program
            .actions
            .iter()
            .flat_map(|a| a.rules.iter().flat_map(|r| &r.effects).chain(&a.effects))
            .filter_map(|e| match &e.kind {
                EffectDefKind::Send { method, .. } => Some(method.clone()),
                _ => None,
            })
            .collect();
        self.spec_deps.insert(
            name.name.clone(),
            SpecInfo {
                ports: ports.clone(),
                states,
                sends,
            },
        );
        self.entry_points.insert(
            name.name.clone(),
            ports.iter().map(|(e, _)| e.clone()).collect(),
        );
        Some(DependencyDef {
            name: name.name.clone(),
            imitation: String::new(),
            host,
            port,
            tls,
            settings: Vec::new(),
            resources: Vec::new(),
            // Run live, it is reached where its service is (ADR 0063).
            live: self.live_specs.get(&name.name).map(|prefix| {
                ports
                    .iter()
                    .map(|(entry, port)| (entry.clone(), format!("{prefix}__{port}")))
                    .collect()
            }),
            spec: Some(Arc::new(SpecDef {
                file: path,
                src,
                program,
                settings: values,
                ports,
                live: Arc::clone(&self.live),
            })),
        })
    }

    /// A setting's value for a dependency imitated from a specification: text, in which `{<service>.<port>}`
    /// stands for that port (ADR 0031). The port is checked once the services are known.
    fn setting_text(&mut self, e: &Expr) -> Option<String> {
        let ExprKind::Str(parts) = &e.kind else {
            self.error(
                e.span.clone(),
                "a setting of a specification is text, such as \"whsec_test\"",
            );
            return None;
        };
        let mut out = String::new();
        for p in parts {
            match p {
                StrPart::Lit(s) => out.push_str(s),
                StrPart::Interp(inner) => match &inner.kind {
                    ExprKind::Read(service, port) => {
                        self.setting_ports.push((
                            service.name.clone(),
                            port.name.clone(),
                            inner.span.clone(),
                        ));
                        out.push_str(&format!("{}.{}", service.name, port.name));
                    }
                    _ => {
                        self.error(
                            inner.span.clone(),
                            "only a port of a service, such as `{deposits.api}`, can be used inside `{…}` in a setting",
                        );
                        return None;
                    }
                },
            }
        }
        Some(out)
    }

    /// Checks the ports the settings of dependencies name, once the services are known.
    pub(super) fn check_setting_ports(&mut self) {
        for (service, port, span) in std::mem::take(&mut self.setting_ports) {
            match self.ports_of(&service) {
                Some(ports) if ports.contains(&port) => {}
                Some(_) => self.error(span, format!("`{port}` is not a port of `{service}`")),
                None => self.error(span, format!("`{service}` is not a service")),
            }
        }
    }

    /// A type of the checker `from`, as this checker knows it.
    pub(super) fn import(&mut self, from: &Checker, ty: &Ty) -> Ty {
        match from.resolve(ty) {
            Ty::Text => Ty::Text,
            Ty::Num => Ty::Num,
            Ty::Bool => Ty::Bool,
            Ty::Duration => Ty::Duration,
            Ty::Time => Ty::Time,
            Ty::Handle => Ty::Handle,
            Ty::Map(k, v) => {
                let (k, v) = (self.import(from, &k), self.import(from, &v));
                Ty::Map(Box::new(k), Box::new(v))
            }
            Ty::Set(e) => Ty::Set(Box::new(self.import(from, &e))),
            Ty::List(e) => Ty::List(Box::new(self.import(from, &e))),
            Ty::Record(r) => {
                let fields = from
                    .fields_of(r)
                    .into_iter()
                    .map(|(k, t)| (k, self.import(from, &t)))
                    .collect();
                self.new_record(fields)
            }
            Ty::Var(_) => self.fresh(),
        }
    }

    /// Checks an `expect http` line (ADR 0021, 0031, 0052): to a written-out destination; to a port of a
    /// dependency imitated from a specification, with `answered with`; owed by such a dependency, `to` a
    /// port of a service `from` the dependency; or, in a dependency's own specification, to a URL.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn http_effect(
        &mut self,
        e: &Effect,
        method: &Ident,
        path: &Expr,
        destination: Option<&Expr>,
        from: Option<&Ident>,
        fields: &[(Ident, Expr)],
        answered: &[(Ident, Expr)],
        scope: &Scope,
        bound: &mut Vec<(String, Ty, Span)>,
    ) -> Option<EffectDefKind> {
        let owed = e.eventually.is_some() || self.owing;
        // A request a dependency sends to a URL, with the values it sends (ADR 0031).
        let Some(destination) = destination else {
            if !(self.as_dependency || self.imitated_only) || !owed {
                self.error(
                    method.span.clone(),
                    "a request the service sends goes `to` a destination, as in `to \"hooks.test:80\"`; only a dependency's specification sends to a URL, on an `eventually` line (ADR 0031, 0040)",
                );
                return None;
            }
            let ty = self.infer(path, scope);
            if !self.unify(&ty, &Ty::Text) {
                self.error(
                    path.span.clone(),
                    "the URL is text, such as \"{webhook_url}\"",
                );
            }
            let (mut headers, mut body) = (None, None);
            for (name, value) in fields {
                match name.name.as_str() {
                    "headers" => {
                        let ty = self.infer(value, scope);
                        let record = self.new_record(BTreeMap::new());
                        if !self.unify(&ty, &record) {
                            self.error(value.span.clone(), "`headers` is an object of text");
                        }
                        headers = Some(value.clone());
                    }
                    "body" => {
                        let ty = self.infer(value, scope);
                        self.wire(ty, value);
                        body = Some(value.clone());
                    }
                    _ => self.error(
                        name.span.clone(),
                        format!(
                            "`{}` is not part of a request; a request has `headers` and `body`",
                            name.name
                        ),
                    ),
                }
            }
            if let Some((name, _)) = answered.first() {
                self.error(
                    name.span.clone(),
                    "the service's answer to what a dependency sends is checked in the service's own specification",
                );
            }
            return Some(EffectDefKind::Send {
                method: method.name.clone(),
                url: path.clone(),
                headers,
                body,
            });
        };
        let start = bound.len();
        let path = self.path_pattern(path, scope, bound);
        // A name bound earlier on the line may be used later on it, as a value it must have (ADR 0031).
        let seen = |bound: &[(String, Ty, Span)]| -> BTreeMap<String, Ty> {
            let mut names = scope.bindings.cloned().unwrap_or_default();
            names.extend(
                bound[start..]
                    .iter()
                    .map(|(n, t, _)| (n.clone(), t.clone())),
            );
            names
        };
        let (mut headers, mut body) = (None, None);
        for (name, value) in fields {
            let names = seen(bound);
            let scope = &Scope {
                bindings: Some(&names),
                ..*scope
            };
            match name.name.as_str() {
                "headers" if headers.is_none() => {
                    self.headers_pattern(value, scope, bound);
                    headers = Some(value.clone());
                }
                "body" if body.is_none() => {
                    self.value_pattern(value, scope, bound, "a body");
                    body = Some(value.clone());
                }
                "headers" | "body" => self.error(
                    name.span.clone(),
                    format!("`{}` is already given on this line", name.name),
                ),
                _ => self.error(
                    name.span.clone(),
                    format!(
                        "`{}` cannot be checked on a request; only `headers` and `body` can",
                        name.name
                    ),
                ),
            }
        }
        if let ExprKind::Read(target, port) = &destination.kind {
            // To a port of a dependency imitated from a specification (ADR 0031).
            if let Some(info) = self.spec_deps.get(&target.name).cloned() {
                if !info.ports.iter().any(|(e, _)| *e == port.name) {
                    let known = protocol::names(info.ports.iter().map(|(e, _)| e.as_str()));
                    let its = if info.ports.len() == 1 {
                        "its port is"
                    } else {
                        "its ports are"
                    };
                    self.error(
                        port.span.clone(),
                        format!(
                            "`{}` is not a port of `{}`; {its} {known}",
                            port.name, target.name
                        ),
                    );
                }
                if owed {
                    self.error(
                        method.span.clone(),
                        "a call the service makes is expected in its step; `eventually` is for what may come after later steps (ADR 0052)",
                    );
                }
                if let Some(f) = from {
                    self.error(
                        f.span.clone(),
                        "`from` names who sends a request a dependency owes; a call to a dependency is the service's",
                    );
                }
                let decl = protocol::adapter("http")
                    .expect("http is built in")
                    .declaration();
                let expect = Expect {
                    fields: answered.to_vec(),
                    within: None,
                    where_: None,
                };
                let names = seen(bound);
                let scope = &Scope {
                    bindings: Some(&names),
                    ..*scope
                };
                let answered = self.expect(decl, &expect, scope, scope.params, bound);
                return Some(EffectDefKind::Call {
                    dependency: target.name.clone(),
                    entry: port.name.clone(),
                    method: method.name.clone(),
                    path: path?,
                    headers,
                    body,
                    answered,
                });
            }
            // Owed by a dependency, to a port of a service (ADR 0052).
            if let Some(ports) = self.ports_of(&target.name).map(<[String]>::to_vec) {
                if !ports.contains(&port.name) {
                    self.error(
                        port.span.clone(),
                        format!("`{}` is not a port of `{}`", port.name, target.name),
                    );
                }
                let Some(sender) = from else {
                    self.error(
                        destination.span.clone(),
                        format!(
                            "a request to `{}.{}` comes from a dependency, named with `from`, on an `eventually` line (ADR 0052)",
                            target.name, port.name
                        ),
                    );
                    return None;
                };
                match self.spec_deps.get(&sender.name) {
                    None => self.error(
                        sender.span.clone(),
                        format!(
                            "`{}` is not a dependency imitated from a specification, which is what sends a request owed to the service",
                            sender.name
                        ),
                    ),
                    Some(info) if !info.sends.contains(&method.name) => self.error(
                        method.span.clone(),
                        format!(
                            "no `eventually` line of `{}`'s specification sends a {} request",
                            sender.name, method.name
                        ),
                    ),
                    Some(_) => {}
                }
                if !owed {
                    self.error(
                        method.span.clone(),
                        "what a dependency sends the service comes after its step, on an `eventually` line (ADR 0052)",
                    );
                }
                if let Some((name, _)) = answered.first() {
                    self.error(
                        name.span.clone(),
                        "the service's answer to what a dependency sends is its `expect response` line, in the line's block",
                    );
                }
                return Some(EffectDefKind::Http {
                    method: method.name.clone(),
                    path: path?,
                    destination: format!("{}.{}", target.name, port.name),
                    from: Some(sender.name.clone()),
                    headers,
                    body,
                });
            }
        }
        let destination = self.destination(destination, true);
        if let Some(f) = from {
            self.error(
                f.span.clone(),
                "`from` names the dependency that sends a request to a port of a service (ADR 0052)",
            );
        }
        if let Some((name, _)) = answered.first() {
            self.error(
                name.span.clone(),
                "`answered with` checks the answer of a dependency imitated from its specification, whose port the line goes `to`; the framework answers a written-out destination `204` (ADR 0031)",
            );
        }
        Some(EffectDefKind::Http {
            method: method.name.clone(),
            path: path?,
            destination: destination?,
            from: None,
            headers,
            body,
        })
    }

    /// The values `any` names in the targets of a rule's `afterwards` lines, which a dependency imitated
    /// from its specification picks (ADR 0031), each with a type of its own and its condition; and the
    /// lines with each such `any` read as its name.
    #[allow(clippy::type_complexity)]
    pub(super) fn picks(
        &mut self,
        posts: &[(&Post, Span)],
    ) -> (Vec<(String, Ty, Option<Expr>)>, Vec<(Post, Span)>) {
        let mut picks = Vec::new();
        let mut read = Vec::new();
        for (p, span) in posts {
            let post = match p {
                Post::Becomes(target, value) => match &target.kind {
                    ExprKind::Index(x, key) if matches!(key.kind, ExprKind::Any(..)) => {
                        let ExprKind::Any(id, condition) = &key.kind else {
                            unreachable!()
                        };
                        if !(self.as_dependency || self.imitated_only) {
                            self.error(
                                key.span.clone(),
                                "`any` in an `afterwards` line's target is a value a dependency picks, in the specification it is imitated from (ADR 0031)",
                            );
                        }
                        let ty = self.fresh();
                        picks.push((id.name.clone(), ty, condition.as_deref().cloned()));
                        let name = Expr {
                            kind: ExprKind::Name(id.name.clone()),
                            span: id.span.clone(),
                        };
                        let target = Expr {
                            kind: ExprKind::Index(x.clone(), Box::new(name)),
                            span: target.span.clone(),
                        };
                        Post::Becomes(target, value.clone())
                    }
                    _ => (*p).clone(),
                },
                _ => (*p).clone(),
            };
            read.push((post, span.clone()));
        }
        (picks, read)
    }
}
