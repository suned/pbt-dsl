//! Runs a checked specification as a state machine for the runtime (`pbt_runtime::stateful`).

use std::collections::BTreeMap;
use std::path::Path;

use pbt_runner::Sut;
use pbt_runtime::stateful::StateMachine;
use pbt_runtime::{Choices, Kind, Violation};

use crate::check::{self, ActionDef, Program, ServiceConfig, Update};
use crate::diag;
use crate::parser;
use crate::protocol::http;
use crate::random;
use crate::syntax::{BinOp, Expr, ExprKind, StrPart};
use crate::value::Value;

/// A loaded and checked specification.
#[derive(Debug, Clone)]
pub struct Spec {
    program: Program,
}

/// One action with its drawn arguments: what a test case is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub action: String,
    pub args: Vec<(String, Value)>,
    index: usize,
}

impl Call {
    /// The argument `name`, if it is text.
    pub fn text_arg(&self, name: &str) -> Option<&str> {
        self.args.iter().find_map(|(n, v)| match v {
            Value::Text(s) if n == name => Some(s.as_str()),
            _ => None,
        })
    }
}

/// The model during a test case.
#[derive(Debug, Clone)]
pub struct Model {
    state: BTreeMap<String, Value>,
    /// The values drawn so far from each `random` definition, for `earlier`. Generation state, not part
    /// of the specification's model.
    drawn: Vec<Vec<Value>>,
}

/// The running service, by port name. Version 1 has one port, so this is built from one SUT; keeping the
/// step that connects a port name to an address separate lets a run configuration replace it (ADR 0012).
pub struct Ports {
    by_name: BTreeMap<String, Box<dyn Sut>>,
}

/// A response's fields, or why there is no response.
pub type Response = Result<Vec<(&'static str, Value)>, String>;

impl Spec {
    /// Parses and checks a specification. Errors come back rendered, ready to print.
    pub fn parse(name: &str, src: &str) -> Result<Spec, String> {
        let file = parser::parse(src).map_err(|d| diag::render(name, src, &[d]))?;
        let program = check::check(&file).map_err(|ds| diag::render(name, src, &ds))?;
        Ok(Spec { program })
    }

    pub fn load(path: &Path) -> Result<Spec, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Spec::parse(&path.display().to_string(), &src)
    }

    /// The service the specification describes, and how to set it up (ADR 0013).
    pub fn service(&self) -> &ServiceConfig {
        &self.program.service
    }

    /// The names of the actions and invariants, in the order they are declared.
    pub fn actions(&self) -> Vec<&str> {
        self.program
            .actions
            .iter()
            .map(|a| a.name.as_str())
            .collect()
    }

    /// Connects the service's one port to `sut`.
    pub fn ports(&self, sut: Box<dyn Sut>) -> Ports {
        Ports {
            by_name: BTreeMap::from([(self.program.port.clone(), sut)]),
        }
    }

    fn action(&self, call: &Call) -> &ActionDef {
        &self.program.actions[call.index]
    }
}

/// The names an expression can see: an action's arguments, then the state.
struct Env<'a> {
    args: &'a [(String, Value)],
    state: &'a BTreeMap<String, Value>,
}

impl Env<'_> {
    fn lookup(&self, name: &str) -> &Value {
        self.args
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
            .or_else(|| self.state.get(name))
            .unwrap_or_else(|| panic!("the checker resolved `{name}`"))
    }
}

/// An expression could not be evaluated, although it passed the checker, such as `store[key]` for a key
/// that is not in `store`. It is a mistake in the specification, not in the service.
#[derive(Debug)]
struct EvalError(String);

fn eval(e: &Expr, env: &Env) -> Result<Value, EvalError> {
    Ok(match &e.kind {
        ExprKind::Num(n) => Value::Num(*n),
        ExprKind::List(_) | ExprKind::Duration(..) => {
            unreachable!("checked: lists and durations appear only in the service block")
        }
        ExprKind::Name(n) => env.lookup(n).clone(),
        ExprKind::EmptyMap => Value::Map(BTreeMap::new()),
        ExprKind::Str(parts) => Value::Text(interpolate(parts, env, |s| s.to_string())?),
        ExprKind::Count(inner) => match eval(inner, env)? {
            Value::Map(m) => Value::Num(m.len() as i64),
            other => unreachable!("checked: count of {other}"),
        },
        ExprKind::Index(m, k) => {
            let (map, key) = (eval(m, env)?, eval(k, env)?);
            let Value::Map(map) = map else {
                unreachable!("checked: indexing {map}")
            };
            map.get(&key).cloned().ok_or_else(|| {
                EvalError(format!(
                    "`{}` has no entry for {key}",
                    crate::format::expr(m)
                ))
            })?
        }
        ExprKind::Not(inner) => Value::Bool(!truth(inner, env)?),
        ExprKind::Binary(op, l, r) => Value::Bool(match op {
            BinOp::And => truth(l, env)? && truth(r, env)?,
            BinOp::Or => truth(l, env)? || truth(r, env)?,
            BinOp::Eq => eval(l, env)? == eval(r, env)?,
            BinOp::Ne => eval(l, env)? != eval(r, env)?,
            BinOp::In | BinOp::NotIn => {
                let key = eval(l, env)?;
                let Value::Map(map) = eval(r, env)? else {
                    unreachable!("checked: `in` a map")
                };
                map.contains_key(&key) == (*op == BinOp::In)
            }
        }),
    })
}

fn truth(e: &Expr, env: &Env) -> Result<bool, EvalError> {
    match eval(e, env)? {
        Value::Bool(b) => Ok(b),
        other => unreachable!("checked: condition is {other}"),
    }
}

/// A string's text, with each `{…}` value passed through `encode`.
fn interpolate(
    parts: &[StrPart],
    env: &Env,
    encode: impl Fn(&str) -> String,
) -> Result<String, EvalError> {
    let mut out = String::new();
    for part in parts {
        match part {
            StrPart::Lit(s) => out.push_str(s),
            StrPart::Interp(e) => out.push_str(&encode(&eval(e, env)?.to_text())),
        }
    }
    Ok(out)
}

/// A mistake in the specification that only shows while it runs, such as `store[key]` for a key that is
/// not in `store`. It stops the run as a panic with this payload, so that a caller can report it as a
/// problem with the specification rather than with the service.
#[derive(Debug, Clone)]
pub struct SpecMistake(pub String);

fn spec_error(action: &str, e: EvalError) -> ! {
    std::panic::panic_any(SpecMistake(format!("in `{action}`: {}", e.0)))
}

impl StateMachine for Spec {
    type Model = Model;
    type Command = Call;
    type Sut = Ports;
    type Response = Response;

    fn init_model(&self) -> Model {
        let env = Env {
            args: &[],
            state: &BTreeMap::new(),
        };
        let state = self
            .program
            .states
            .iter()
            .map(|(name, init)| {
                let v = eval(init, &env).unwrap_or_else(|e| spec_error(name, e));
                (name.clone(), v)
            })
            .collect();
        Model {
            state,
            drawn: vec![Vec::new(); self.program.randoms.len()],
        }
    }

    fn gen_command(&self, model: &Model, c: &mut Choices) -> Call {
        let actions = &self.program.actions;
        let index = c.draw(actions.len() as u64 - 1) as usize;
        let action = &actions[index];
        let args = action
            .params
            .iter()
            .map(|(name, random)| {
                let alts = &self.program.randoms[*random].alts;
                let value = c.span(|c| random::draw(alts, &model.drawn, c));
                (name.clone(), value)
            })
            .collect();
        Call {
            action: action.name.clone(),
            args,
            index,
        }
    }

    fn run(&self, ports: &mut Ports, call: &Call) -> Response {
        let action = self.action(call);
        let req = &action.request;
        // Requests are built from the arguments only; the checker rejects state in a request.
        let state = BTreeMap::new();
        let env = Env {
            args: &call.args,
            state: &state,
        };
        let ExprKind::Str(parts) = &req.path.kind else {
            unreachable!("checked: the path is a string")
        };
        let path = interpolate(parts, &env, http::encode_path_segment)
            .unwrap_or_else(|e| spec_error(&action.name, e));
        let body = req.body.as_ref().map(|b| {
            eval(b, &env)
                .unwrap_or_else(|e| spec_error(&action.name, e))
                .to_text()
        });
        let sut = &ports.by_name[&req.port];
        let mut stream = sut.connect().map_err(|e| e.to_string())?;
        http::perform(&mut stream, &req.method, &path, body.as_deref())
    }

    fn check(&self, model: &mut Model, call: &Call, response: &Response) -> Result<(), Violation> {
        let action = self.action(call);
        for ((_, value), (_, random)) in call.args.iter().zip(&action.params) {
            if !model.drawn[*random].contains(value) {
                model.drawn[*random].push(value.clone());
            }
        }

        let env = Env {
            args: &call.args,
            state: &model.state,
        };
        let value = |e: &Expr| eval(e, &env).unwrap_or_else(|err| spec_error(&action.name, err));
        let holds = |e: &Expr| truth(e, &env).unwrap_or_else(|err| spec_error(&action.name, err));
        let rule = action
            .rules
            .iter()
            .find(|r| r.when.as_ref().is_none_or(holds))
            .expect("checked: the rules end with `otherwise`");
        let expected: Vec<(&str, Value)> = rule
            .fields
            .iter()
            .map(|(f, e)| (f.as_str(), value(e)))
            .collect();
        let show = |fields: &[(&str, Value)]| {
            fields
                .iter()
                .map(|(f, v)| format!("{f} {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let observed = match response {
            Err(e) => Some(format!("no response: {e}")),
            Ok(fields) => {
                let observed: Vec<(&str, Value)> = expected
                    .iter()
                    .map(|(f, _)| {
                        let v = fields.iter().find(|(n, _)| n == f).map(|(_, v)| v.clone());
                        (*f, v.expect("the protocol returns every field it defines"))
                    })
                    .collect();
                (observed != expected).then(|| show(&observed))
            }
        };
        if let Some(observed) = observed {
            return Err(Violation {
                kind: if action.invariant {
                    Kind::Invariant
                } else {
                    Kind::Response
                },
                check: action.name.clone(),
                expected: show(&expected),
                observed,
            });
        }

        // Every right-hand side reads the state before the action, so evaluate them all before applying.
        let updates: Vec<(&Update, Option<Value>, Value)> = action
            .updates
            .iter()
            .map(|u| match u {
                Update::Set(_, e) => (u, None, value(e)),
                Update::Put(_, k, e) => (u, Some(value(k)), value(e)),
                Update::Remove(_, k) => (u, None, value(k)),
            })
            .collect();
        for (update, key, value) in updates {
            match update {
                Update::Set(x, _) => {
                    model.state.insert(x.clone(), value);
                }
                Update::Put(x, ..) => {
                    if let Some(Value::Map(m)) = model.state.get_mut(x) {
                        m.insert(key.expect("a key"), value);
                    }
                }
                Update::Remove(x, _) => {
                    if let Some(Value::Map(m)) = model.state.get_mut(x) {
                        m.remove(&value);
                    }
                }
            }
        }
        Ok(())
    }
}
