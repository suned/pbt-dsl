//! A dependency imitated from its own specification (ADR 0031): an imitation (ADR 0037) whose operations
//! are the specification's actions. It answers a request as the action whose request line it reads back
//! into says: it applies the rule that holds, draws one of its alternatives and the values the dependency
//! picks, answers what the `expect response` line says, applies the `afterwards` lines, and owes what its
//! `eventually` lines send (ADR 0052). Its effect lines are not performed.
//!
//! It draws from the test case's choices, which the framework lends it while a step runs, so that a shrunk
//! failure keeps only the alternatives and the values it needs.

use std::sync::Arc;

use pbt_imitation::{Answer, Chooser, Handled, Instance, Performed, Refusal, Request, RequestId};
use pbt_runtime::Choices;

use super::*;
use crate::check::SpecDef;

/// How many values the imitation draws for an `any` before it gives up on meeting its condition.
const PICK_ATTEMPTS: usize = 100;

/// Something the dependency owes the service, made by one of its `eventually` lines (ADR 0052), with the
/// names the line sees as its action saw them, and the state as it was after the action.
#[derive(Debug, Clone)]
pub(crate) struct Obligation {
    /// Its number, in the order owed within the test case.
    pub id: usize,
    pub action: String,
    pub def: EffectDef,
    pub each: Vec<(String, Value)>,
    pub args: Vec<(String, Value)>,
    pub bindings: Vec<(String, Value)>,
    /// Shared with the other obligations of the same action, and with the imitation's copies.
    pub state: Arc<BTreeMap<String, Value>>,
    pub members: Arc<BTreeMap<String, Vec<Value>>>,
}

/// A request an obligation sends, evaluated at the time it is sent.
#[derive(Debug, Clone)]
pub(crate) struct Sending {
    pub method: String,
    /// The URL's host, as the specification writes it: `<service>.<port>` for a setting that named one.
    pub host: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Obligation {
    /// The request it sends at `now`, on the service's clock.
    pub fn sending(&self, defs: &[RandomDef], now: i64) -> Result<Sending, String> {
        let EffectDefKind::Send {
            method,
            url,
            headers,
            body,
        } = &self.def.kind
        else {
            unreachable!("an obligation sends")
        };
        let mut state = (*self.state).clone();
        state.insert(NOW.to_string(), Value::Time(now));
        let mut bindings = self.bindings.clone();
        bindings.extend(self.each.iter().cloned());
        let env = Env {
            args: &self.args,
            bindings: &bindings,
            state: &state,
            defs,
            members: Some(&self.members),
        };
        let url = eval(url, &env).map_err(|e| e.0)?.to_text();
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| format!("`{url}` is not an http:// URL"))?;
        let (host, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let headers = match headers {
            None => Vec::new(),
            Some(h) => match eval(h, &env).map_err(|e| e.0)? {
                Value::Object(fields) => {
                    fields.into_iter().map(|(k, v)| (k, v.to_text())).collect()
                }
                other => return Err(format!("the headers are {other}, not an object")),
            },
        };
        let body = match body {
            None => String::new(),
            Some(b) => match eval(b, &env).map_err(|e| e.0)? {
                Value::Text(t) => t,
                other => other.to_json().to_string(),
            },
        };
        Ok(Sending {
            method: method.clone(),
            host: host.to_string(),
            path: path.to_string(),
            headers,
            body,
        })
    }
}

/// The imitation's state during a test case.
#[derive(Clone)]
pub(crate) struct SpecImitation {
    def: Arc<SpecDef>,
    state: BTreeMap<String, Value>,
    members: BTreeMap<String, Vec<Value>>,
    /// What the service sent it since the last look, with what it answered.
    calls: Vec<pbt_imitation::Observed>,
    /// Everything it has owed the service, in order (ADR 0052).
    pub owed: Vec<Obligation>,
    /// Mistakes in its specification found while answering, which are not the service's.
    pub mistakes: Vec<String>,
    /// The rules it has applied in this test case, by the action's index and the rule's group (ADR 0056).
    pub applied: BTreeSet<(usize, usize)>,
}

impl std::fmt::Debug for SpecImitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpecImitation")
            .field("file", &self.def.file)
            .field("state", &self.state)
            .finish()
    }
}

impl SpecImitation {
    pub fn new(def: Arc<SpecDef>) -> Result<SpecImitation, String> {
        let program = &def.program;
        let env = Env {
            args: &[],
            bindings: &[],
            state: &BTreeMap::new(),
            defs: &program.randoms,
            members: None,
        };
        let mut state = BTreeMap::from([(NOW.to_string(), Value::Time(START))]);
        for (name, init) in &program.states {
            state.insert(name.clone(), eval(init, &env).map_err(|e| e.0)?);
        }
        for (name, value) in &def.settings {
            state.insert(name.clone(), Value::Text(value.clone()));
        }
        let mut members = BTreeMap::new();
        for (name, v) in &state {
            enter(&mut members, name, v);
        }
        Ok(SpecImitation {
            def,
            state,
            members,
            calls: Vec::new(),
            owed: Vec::new(),
            mistakes: Vec::new(),
            applied: BTreeSet::new(),
        })
    }

    /// Its states, as the user's specification reads them, `<dependency>.<state>` (ADR 0031).
    pub fn states(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.state
            .iter()
            .filter(|(n, _)| self.def.program.states.iter().any(|(s, _)| s == *n))
    }

    /// The actions whose request line reads back `request`, with the arguments read back.
    fn read_back(&self, request: &Request) -> Vec<(usize, Vec<(String, Value)>)> {
        let program = &self.def.program;
        // The port it arrived at: the one it was sent to, or the only one, for a request sent to the
        // dependency's own address (ADR 0061).
        let Some(port) = self.entry(request).map(|(_, port)| port) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, a) in program.actions.iter().enumerate() {
            let Some(req) = &a.request else { continue };
            if req.port != *port || req.protocol != "http" {
                continue;
            }
            let mut args = Vec::new();
            if read_request(a, req, request, &program.randoms, &mut args) {
                out.push((i, args));
            }
        }
        out
    }

    /// For a search of the model, with no service running (ADR 0078): a value drawn with `c` from the
    /// `random` definition of the argument that reads `value` back from `request`, which the imitation then
    /// holds, as a service that meets this specification would send. `None` when no argument reads it.
    pub(crate) fn draw_for(
        &self,
        request: &Request,
        value: &Value,
        c: &mut Choices,
    ) -> Option<Value> {
        let program = &self.def.program;
        let found = self.read_back(request);
        let [(index, args)] = found.as_slice() else {
            return None;
        };
        let (_, r) = program.actions[*index]
            .params
            .iter()
            .zip(args)
            .find(|(_, (_, v))| v == value)?
            .0;
        let no_earlier = vec![Vec::new(); program.randoms.len()];
        let sources = random::Sources {
            earlier: &no_earlier,
            members: &self.members,
            defs: &program.randoms,
        };
        let alts = &program.randoms[*r].alts;
        random::ready(alts, &sources).then(|| random::draw(alts, &sources, c))
    }

    /// Answers `request`, with the test case's choices `c`.
    fn answer(&mut self, now: i64, request: &Request, c: &mut Choices) -> Result<Handled, String> {
        let def = Arc::clone(&self.def);
        let program = &def.program;
        let file = def.file.clone();
        let shown = format!("{} {}", request.method, request.path);
        let found = self.read_back(request);
        let (index, args) = match found.as_slice() {
            [] => {
                return Ok(Handled::Unsupported(format!(
                    "{shown}, which no action of `{file}` reads"
                )));
            }
            [one] => one.clone(),
            [a, b, ..] => {
                return Err(format!(
                    "{shown} is read by both `{}` and `{}` of `{file}`; one request is one action's",
                    program.actions[a.0].name, program.actions[b.0].name
                ));
            }
        };
        let action = &program.actions[index];
        self.state.insert(NOW.to_string(), Value::Time(now));
        // What the service sent, outside what the action's arguments may be, is used outside the
        // dependency's specification (ADR 0031).
        for ((name, value), (_, random)) in args.iter().zip(&action.params) {
            if !random::member(&program.randoms[*random].alts, value, &program.randoms) {
                let observed = self.observed(request, None, &[], "");
                self.calls.push(pbt_imitation::Observed {
                    fields: observed
                        .fields
                        .into_iter()
                        .chain([(
                            "outside".to_string(),
                            pbt_imitation::Val::Text(format!(
                                "`{name}` is {value}, which `{}` does not hold",
                                program.randoms[*random].name
                            )),
                        )])
                        .collect(),
                    ..observed
                });
                return Ok(Handled::Answer {
                    answer: Answer {
                        status: 400,
                        headers: Vec::new(),
                        body: Vec::new(),
                    },
                    poll: false,
                });
            }
        }
        let fields = self.apply(index, &args, c)?;
        let answer = response(&fields);
        // A request the specification sends, as another part of the system, is not the service's call
        // (ADR 0031).
        if request.client == pbt_imitation::Client::Service {
            let body = String::from_utf8_lossy(&answer.body).into_owned();
            let observed = self.observed(request, Some(answer.status), &answer.headers, &body);
            self.calls.push(observed);
        }
        Ok(Handled::Answer {
            answer,
            poll: false,
        })
    }

    /// Its state and the order of its members, for what a delivery to one of its consumers would take
    /// (ADR 0061).
    pub fn model(&self) -> (&BTreeMap<String, Value>, &BTreeMap<String, Vec<Value>>) {
        (&self.state, &self.members)
    }

    /// Applies action `index` with `args`, with the test case's choices `c`: the rule that holds, one of its
    /// alternatives, its `afterwards` lines, and what it owes (ADR 0031, 0052). Returns its response's
    /// fields as the rule draws them.
    fn apply(
        &mut self,
        index: usize,
        args: &[(String, Value)],
        c: &mut Choices,
    ) -> Result<Vec<(String, Value)>, String> {
        let def = Arc::clone(&self.def);
        let program = &def.program;
        let action = &program.actions[index];
        let args = args.to_vec();
        let defs = &program.randoms;
        let env = Env {
            args: &args,
            bindings: &[],
            state: &self.state,
            defs,
            members: Some(&self.members),
        };
        let first = rule(action, &env).map_err(|e| e.0)?;
        self.applied.insert((index, first.group));
        // One of the rule's alternatives, the first when shrunk (ADR 0031).
        let group: Vec<&check::Rule> = action
            .rules
            .iter()
            .filter(|r| r.group == first.group)
            .collect();
        let chosen = if group.len() > 1 {
            c.draw(group.len() as u64 - 1) as usize
        } else {
            0
        };
        let rule = group[chosen];
        let mut bindings: Vec<(String, Value)> = Vec::new();
        let mut fields = Vec::new();
        for (name, pattern) in &rule.fields {
            let v = self.generate(pattern, &args, &mut bindings, rule.where_.as_ref(), c)?;
            fields.push((name.clone(), v));
        }
        for pick in &rule.picks {
            let v = self.pick(&pick.name, pick.condition.as_ref(), &args, &bindings, c)?;
            bindings.push((pick.name.clone(), v));
        }
        let env = Env {
            args: &args,
            bindings: &bindings,
            state: &self.state,
            defs,
            members: Some(&self.members),
        };
        let mut changes = Vec::new();
        for u in rule.updates.iter().chain(&action.updates) {
            change(&self.state, u, &env, &mut changes).map_err(|e| e.0)?;
        }
        for ch in changes {
            ch.apply(&mut self.state, &mut self.members);
        }
        // What it owes, seeing the state as it is after the action (ADR 0052).
        let env = Env {
            args: &args,
            bindings: &bindings,
            state: &self.state,
            defs,
            members: Some(&self.members),
        };
        let sends: Vec<&EffectDef> = rule
            .effects
            .iter()
            .chain(&action.effects)
            .filter(|d| matches!(d.kind, EffectDefKind::Send { .. }))
            .collect();
        let lines = expand(&sends, &env).map_err(|e| e.0)?;
        let after = (Arc::new(self.state.clone()), Arc::new(self.members.clone()));
        for line in lines {
            self.owed.push(Obligation {
                id: self.owed.len(),
                action: action.name.clone(),
                def: line.def.clone(),
                each: line.each,
                args: args.clone(),
                bindings: bindings.clone(),
                state: Arc::clone(&after.0),
                members: Arc::clone(&after.1),
            });
        }
        Ok(fields)
    }

    /// The port `request` reached, by the name the user's specification reaches it by and its own request
    /// lines' (ADR 0061): the entry point it was sent to, or the dependency's only port.
    fn entry(&self, request: &Request) -> Option<&(String, String)> {
        let ports = &self.def.ports;
        match &request.entry {
            Some(e) => ports.iter().find(|(name, _)| name == e),
            None => match ports.as_slice() {
                [only] => Some(only),
                _ => None,
            },
        }
    }

    /// What the service sent, and what it got back, as the imitation reports the call.
    fn observed(
        &self,
        request: &Request,
        status: Option<u16>,
        headers: &[(String, String)],
        body: &str,
    ) -> pbt_imitation::Observed {
        use pbt_imitation::Val;
        let object = |h: &[(String, String)]| {
            Val::Object(
                h.iter()
                    .map(|(n, v)| (n.to_ascii_lowercase(), Val::Text(v.clone())))
                    .collect(),
            )
        };
        pbt_imitation::Observed {
            name: "call",
            resource: self
                .entry(request)
                .map(|(e, _)| e.clone())
                .unwrap_or_default(),
            fields: vec![
                ("method".into(), Val::Text(request.method.clone())),
                ("path".into(), Val::Text(request.path.clone())),
                ("headers".into(), object(&request.headers)),
                (
                    "body".into(),
                    Val::Text(String::from_utf8_lossy(&request.body).into_owned()),
                ),
                (
                    "status".into(),
                    status.map_or(Val::Null, |s| Val::Int(i64::from(s))),
                ),
                ("answer_headers".into(), object(headers)),
                ("answer_body".into(), Val::Text(body.to_string())),
            ],
        }
    }

    /// A value for a response pattern: what it says, with a value drawn for each `any`, which `bindings`
    /// then names, meeting its condition and the line's.
    fn generate(
        &self,
        e: &Expr,
        args: &[(String, Value)],
        bindings: &mut Vec<(String, Value)>,
        line: Option<&Expr>,
        c: &mut Choices,
    ) -> Result<Value, String> {
        Ok(match &e.kind {
            ExprKind::Any(id, condition) => {
                let condition = condition.as_deref().or(line);
                let v = self.pick(&id.name, condition, args, bindings, c)?;
                bindings.push((id.name.clone(), v.clone()));
                v
            }
            ExprKind::Object { spread, fields, .. } => {
                let mut out = match spread {
                    Some(s) => match self.value(s, args, bindings)? {
                        Value::Object(o) => o,
                        other => return Err(format!("`...` spreads {other}, not an object")),
                    },
                    None => BTreeMap::new(),
                };
                for f in fields {
                    let v = self.generate(&f.value, args, bindings, line, c)?;
                    out.insert(f.key.clone(), v);
                }
                Value::Object(out)
            }
            ExprKind::List { items, .. } => Value::List(
                items
                    .iter()
                    .map(|i| self.generate(i, args, bindings, line, c))
                    .collect::<Result<_, _>>()?,
            ),
            _ => self.value(e, args, bindings)?,
        })
    }

    fn value(
        &self,
        e: &Expr,
        args: &[(String, Value)],
        bindings: &[(String, Value)],
    ) -> Result<Value, String> {
        let env = Env {
            args,
            bindings,
            state: &self.state,
            defs: &self.def.program.randoms,
            members: Some(&self.members),
        };
        eval(e, &env).map_err(|e| e.0)
    }

    /// A value the dependency picks for `name`, drawn from the `random` definition its condition says it
    /// is `in`, until the condition holds (ADR 0031).
    fn pick(
        &self,
        name: &str,
        condition: Option<&Expr>,
        args: &[(String, Value)],
        bindings: &[(String, Value)],
        c: &mut Choices,
    ) -> Result<Value, String> {
        let defs = &self.def.program.randoms;
        let Some(condition) = condition else {
            return Err(format!(
                "`{name}` is picked by `{}` with nothing to draw it from; say what it is with `where {name} in <random>`",
                self.def.file
            ));
        };
        let Some(domain) = domain_of(name, condition, defs) else {
            return Err(format!(
                "`{name}` is picked by `{}` with nothing to draw it from; add `{name} in <random>` to its condition",
                self.def.file
            ));
        };
        let no_earlier = vec![Vec::new(); defs.len()];
        let sources = random::Sources {
            earlier: &no_earlier,
            members: &self.members,
            defs,
        };
        for _ in 0..PICK_ATTEMPTS {
            let v = c.span(|c| random::draw(&defs[domain].alts, &sources, c));
            let mut with = bindings.to_vec();
            with.push((name.to_string(), v.clone()));
            let env = Env {
                args,
                bindings: &with,
                state: &self.state,
                defs,
                members: Some(&self.members),
            };
            if truth(condition, &env).map_err(|e| e.0)? {
                return Ok(v);
            }
        }
        Err(format!(
            "`{}` found no value for `{name}` that meets `{}` in {PICK_ATTEMPTS} attempts",
            self.def.file,
            crate::format::expr(condition)
        ))
    }
}

/// The `random` definition a condition says `name` is `in`, as one of the conditions joined with `and`.
fn domain_of(name: &str, condition: &Expr, defs: &[RandomDef]) -> Option<usize> {
    match &condition.kind {
        ExprKind::Binary(BinOp::And, a, b) => {
            domain_of(name, a, defs).or_else(|| domain_of(name, b, defs))
        }
        ExprKind::Binary(BinOp::In, a, b) => match (&a.kind, &b.kind) {
            (ExprKind::Name(n), ExprKind::Name(r)) if n == name => {
                defs.iter().position(|d| d.name == *r)
            }
            _ => None,
        },
        _ => None,
    }
}

/// An answer with the response's fields: `status`, `headers` and `body`.
fn response(fields: &[(String, Value)]) -> Answer {
    let mut status = 200;
    let mut headers = Vec::new();
    let mut body = Vec::new();
    for (name, v) in fields {
        match (name.as_str(), v) {
            ("status", Value::Num(n)) => status = *n as u16,
            ("headers", Value::Object(h)) => {
                headers.extend(h.iter().map(|(k, v)| (k.clone(), v.to_text())))
            }
            ("body", Value::Text(t)) => body = t.clone().into_bytes(),
            ("body", Value::Null) => {}
            ("body", other) => {
                body = other.to_json().to_string().into_bytes();
                if !headers
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                {
                    headers.push(("Content-Type".into(), "application/json".into()));
                }
            }
            _ => {}
        }
    }
    Answer {
        status,
        headers,
        body,
    }
}

/// Whether `request` reads back into the arguments of `action`'s request line, which `args` then holds:
/// the method, the path, each header the line gives and the body, with every argument read where the line
/// writes it (ADR 0017, 0031).
pub(super) fn read_request(
    action: &ActionDef,
    req: &RequestDef,
    request: &Request,
    defs: &[RandomDef],
    args: &mut Vec<(String, Value)>,
) -> bool {
    let params: Vec<&str> = action.params.iter().map(|(n, _)| n.as_str()).collect();
    for (name, v) in &req.head {
        match (name.as_str(), v) {
            ("METHOD", HeadValue::Word(m)) => {
                if *m != request.method {
                    return false;
                }
            }
            ("path", HeadValue::Value(e, _)) => {
                let path = request.path.split('?').next().unwrap_or_default();
                if !read_text(e, path, &params, defs, args, true) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    for (name, _, e) in &req.fields {
        match name.as_str() {
            "headers" => {
                let ExprKind::Object { fields, .. } = &e.kind else {
                    return false;
                };
                for f in fields {
                    let Some(actual) = request.header(&f.key) else {
                        return false;
                    };
                    if !read_value(
                        &f.value,
                        &Value::Text(actual.to_string()),
                        &params,
                        defs,
                        args,
                    ) {
                        return false;
                    }
                }
            }
            "body" => {
                let text = String::from_utf8_lossy(&request.body);
                let actual = if req.json.contains(name) {
                    match serde_json::from_str::<Json>(&text) {
                        Ok(j) => from_json(&j),
                        Err(_) => return false,
                    }
                } else {
                    Value::Text(text.into_owned())
                };
                if !read_value(e, &actual, &params, defs, args) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    params.iter().all(|p| args.iter().any(|(n, _)| n == p))
}

/// Reads `actual` back into the arguments `e` is built from: an argument where it stands takes the value,
/// or must have the value it already took; anything else must be what `e` is.
fn read_value(
    e: &Expr,
    actual: &Value,
    params: &[&str],
    defs: &[RandomDef],
    args: &mut Vec<(String, Value)>,
) -> bool {
    match (&e.kind, actual) {
        (ExprKind::Name(n), _) if params.contains(&n.as_str()) => {
            match args.iter().find(|(a, _)| a == n) {
                Some((_, v)) => v == actual,
                None => {
                    args.push((n.clone(), actual.clone()));
                    true
                }
            }
        }
        (
            ExprKind::Object {
                spread: None,
                fields,
                ..
            },
            Value::Object(o),
        ) => {
            o.len() == fields.len()
                && fields.iter().all(|f| {
                    o.get(&f.key)
                        .is_some_and(|v| read_value(&f.value, v, params, defs, args))
                })
        }
        (ExprKind::List { items, .. }, Value::List(l)) => {
            l.len() == items.len()
                && items
                    .iter()
                    .zip(l)
                    .all(|(i, v)| read_value(i, v, params, defs, args))
        }
        (ExprKind::Str(_), Value::Text(t)) => read_text(e, t, params, defs, args, false),
        _ => {
            let env = Env {
                args,
                bindings: &[],
                state: &BTreeMap::new(),
                defs,
                members: None,
            };
            eval(e, &env).is_ok_and(|v| v == *actual)
        }
    }
}

/// Reads text back: each argument inside `{…}` takes what stands there, URL-decoded in a path.
fn read_text(
    e: &Expr,
    actual: &str,
    params: &[&str],
    defs: &[RandomDef],
    args: &mut Vec<(String, Value)>,
    path: bool,
) -> bool {
    let ExprKind::Str(parts) = &e.kind else {
        return false;
    };
    // An argument not read yet is matched as `{any …}` would be.
    let parts: Vec<StrPart> = parts
        .iter()
        .map(|p| match p {
            StrPart::Interp(x) => match &x.kind {
                ExprKind::Name(n)
                    if params.contains(&n.as_str()) && !args.iter().any(|(a, _)| a == n) =>
                {
                    StrPart::Interp(Expr {
                        kind: ExprKind::Any(
                            crate::syntax::Ident {
                                name: n.clone(),
                                span: x.span.clone(),
                            },
                            None,
                        ),
                        span: x.span.clone(),
                    })
                }
                _ => p.clone(),
            },
            StrPart::Lit(_) => p.clone(),
        })
        .collect();
    let env = Env {
        args,
        bindings: &[],
        state: &BTreeMap::new(),
        defs,
        members: None,
    };
    let encode: &dyn Fn(&str) -> String = if path {
        &http::encode_path_segment
    } else {
        &|s: &str| s.to_string()
    };
    match match_text(&parts, actual, &env, encode, path, false) {
        Ok(Some(bound)) => {
            for (n, v) in bound {
                let v = match v {
                    Value::Text(t) if path => Value::Text(http::decode_path_segment(&t)),
                    other => other,
                };
                args.push((n, v));
            }
            true
        }
        _ => false,
    }
}

impl Instance for SpecImitation {
    fn clone_box(&self) -> Box<dyn Instance> {
        Box::new(self.clone())
    }

    fn handle(
        &mut self,
        now: i64,
        _id: RequestId,
        _host: &str,
        request: &Request,
        _c: &mut dyn Chooser,
    ) -> Handled {
        // The test case's choices, lent for the step; outside a step, the simplest ones.
        let live = Arc::clone(&self.def.live);
        let mut slot = live.lock().expect("choices");
        let mut fallback = Choices::replay(&[]);
        let c = slot.as_mut().unwrap_or(&mut fallback);
        match self.answer(now, request, c) {
            Ok(h) => h,
            Err(mistake) => {
                self.mistakes.push(mistake.clone());
                Handled::Unsupported(mistake)
            }
        }
    }

    fn abandon(&mut self, _id: RequestId) {}

    fn ready(&self, _operation: &str, _resource: &str) -> bool {
        false
    }

    /// `deliver` to the action named `resource`, with its arguments `args`: one of its consumers takes what
    /// reached its queue, and the imitation applies the action's rule and `afterwards` lines, but none of
    /// its effect lines (ADR 0061).
    fn perform(
        &mut self,
        now: i64,
        operation: &str,
        resource: &str,
        args: &[(String, pbt_imitation::Val)],
        _c: &mut dyn Chooser,
    ) -> Result<Performed, Refusal> {
        let index = self
            .def
            .program
            .actions
            .iter()
            .position(|a| a.name == resource)
            .filter(|_| operation == "deliver");
        let Some(index) = index else {
            return Err(Refusal::Mistake(format!(
                "`{operation}` is not an operation of a dependency imitated from its specification"
            )));
        };
        let args: Vec<(String, Value)> = args
            .iter()
            .map(|(n, v)| (n.clone(), from_val(v, "message")))
            .collect();
        self.state.insert(NOW.to_string(), Value::Time(now));
        let live = Arc::clone(&self.def.live);
        let mut slot = live.lock().expect("choices");
        let mut fallback = Choices::replay(&[]);
        let c = slot.as_mut().unwrap_or(&mut fallback);
        if let Err(mistake) = self.apply(index, &args, c) {
            self.mistakes.push(mistake);
        }
        Ok(Performed::default())
    }

    fn results(
        &self,
        _operation: &str,
        _delivered: &pbt_imitation::Val,
    ) -> Vec<(String, pbt_imitation::Val)> {
        Vec::new()
    }

    fn advance(&mut self, _now: i64, _c: &mut dyn Chooser) -> Vec<(RequestId, Answer)> {
        Vec::new()
    }

    fn next_deadline(&self) -> Option<i64> {
        None
    }

    fn idle(&self) -> bool {
        true
    }

    fn read(&self, _resource: &str) -> pbt_imitation::Val {
        pbt_imitation::Val::Null
    }

    fn observations(&mut self) -> Vec<pbt_imitation::Observed> {
        std::mem::take(&mut self.calls)
    }

    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}
