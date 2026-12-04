//! Several specifications run together, each live (ADR 0063). What one live service sends another during a
//! step is, for the sender's specification, a call to the dependency that plays the receiver, which its
//! lines take as they take a call to an imitation; and, for the receiver's, an action whose request line
//! reads it back, as an imitation would read it (ADR 0031). That action is checked with the step's own,
//! against the receiver's model: the rule that holds applies, and what the live service answered must be
//! what the rule says.

use super::spec_imitation::read_request;
use super::*;

/// A request a live service sent another during a step, and what came back.
pub(super) struct Exchanged {
    pub dependency: usize,
    pub entry: String,
    /// The request, when it was one.
    pub request: Option<pbt_imitation::Request>,
    pub answer: Vec<u8>,
    /// As the sender's specification sees it: a call to the dependency, as an imitation reports one.
    pub observed: pbt_imitation::Observed,
}

/// What the observer carried, read.
pub(super) fn exchanged(x: &crate::Exchange) -> Exchanged {
    use pbt_imitation::Val;
    let request = pbt_http::parse_request(&x.request)
        .ok()
        .map(|r| pbt_imitation::Request {
            method: r.method,
            path: r.path,
            headers: r.headers,
            body: r.body,
            secure: false,
            entry: Some(x.entry.clone()),
            client: pbt_imitation::Client::Service,
        });
    let answer = pbt_http::parse_response(&x.answer)
        .ok()
        .filter(|_| !x.answer.is_empty());
    let object = |h: &[(String, String)]| {
        Val::Object(
            h.iter()
                .map(|(n, v)| (n.to_ascii_lowercase(), Val::Text(v.clone())))
                .collect(),
        )
    };
    let text = |s: &str| Val::Text(s.to_string());
    let observed = pbt_imitation::Observed {
        name: "call",
        resource: x.entry.clone(),
        fields: vec![
            (
                "method".into(),
                text(request.as_ref().map_or("", |r| r.method.as_str())),
            ),
            (
                "path".into(),
                text(request.as_ref().map_or("", |r| r.path.as_str())),
            ),
            (
                "headers".into(),
                object(request.as_ref().map_or(&[], |r| r.headers.as_slice())),
            ),
            (
                "body".into(),
                Val::Text(
                    request
                        .as_ref()
                        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
                        .unwrap_or_default(),
                ),
            ),
            (
                "status".into(),
                answer
                    .as_ref()
                    .map_or(Val::Null, |a| Val::Int(i64::from(a.status))),
            ),
            (
                "answer_headers".into(),
                object(answer.as_ref().map_or(&[], |a| a.headers.as_slice())),
            ),
            (
                "answer_body".into(),
                text(answer.as_ref().map_or("", |a| a.body.as_str())),
            ),
        ],
    };
    Exchanged {
        dependency: x.dependency,
        entry: x.entry.clone(),
        request,
        answer: x.answer.clone(),
        observed,
    }
}

impl Spec {
    /// The receiver's action that `x` is, with its arguments read back from the request and its response
    /// what the live service answered. A request no action of the receiver's specification reads, or with
    /// arguments outside what it holds, is the sender's violation, named after the step (ADR 0031, 0063).
    pub(super) fn observed_call(
        &self,
        call: &Call,
        x: &Exchanged,
        step_check: &str,
    ) -> Result<(Call, Response), Violation> {
        let d = &self.program.dependencies[x.dependency];
        let file = d.spec.as_ref().map_or("", |s| s.file.as_str());
        let port = d
            .live
            .iter()
            .flatten()
            .find(|(e, _)| *e == x.entry)
            .map(|(_, p)| p.as_str())
            .unwrap_or_default();
        let sender = |observed: String| Violation {
            kind: Kind::Effect,
            check: step_check.to_string(),
            expected: format!(
                "the service sends `{}` requests that `{file}` describes",
                d.name
            ),
            observed,
        };
        let Some(request) = &x.request else {
            return Err(sender(format!(
                "it sent `{}` something that is not an HTTP request",
                d.name
            )));
        };
        let shown = format!("{} {}", request.method, request.path);
        let randoms = &self.program.randoms;
        let found: Vec<(usize, Vec<(String, Value)>)> = self
            .program
            .actions
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let req = a.request.as_ref()?;
                if req.port != port || req.protocol != "http" {
                    return None;
                }
                let mut args = Vec::new();
                read_request(a, req, request, randoms, &mut args).then_some((i, args))
            })
            .collect();
        let (index, args) = match found.as_slice() {
            [] => {
                return Err(sender(format!(
                    "it sent {shown}, which no action of `{file}` reads"
                )));
            }
            [one] => one.clone(),
            [a, b, ..] => {
                return Err(Violation {
                    kind: Kind::Specification,
                    check: step_check.to_string(),
                    expected: String::new(),
                    observed: format!(
                        "{shown} is read by both `{}` and `{}`; one request is one action's",
                        self.program.actions[a.0].name, self.program.actions[b.0].name
                    ),
                });
            }
        };
        let action = &self.program.actions[index];
        // What the service sent, outside what the action's arguments may be, is used outside the receiver's
        // specification (ADR 0031).
        for ((name, value), (_, random)) in args.iter().zip(&action.params) {
            if !random::member(&randoms[*random].alts, value, randoms) {
                return Err(Violation {
                    kind: Kind::Effect,
                    check: step_check.to_string(),
                    expected: format!("the service uses `{}` within its specification", d.name),
                    observed: format!(
                        "{shown}: `{name}` is {value}, which `{}` does not hold",
                        randoms[*random].name
                    ),
                });
            }
        }
        let fields = if x.answer.is_empty() {
            Err(NoResponse::Failed(
                "the live service gave no answer".to_string(),
            ))
        } else {
            protocol::adapter("http")
                .expect("http is built in")
                .decode(protocol::Received::Bytes(&x.answer))
                .map_err(NoResponse::Failed)
        };
        let sub = Call {
            action: action.name.clone(),
            args,
            index,
            now: call.now,
            delivery: None,
            new_environment: false,
            routing: Vec::new(),
            chosen: Vec::new(),
            departures: Vec::new(),
            disconnect: 0,
            owed: None,
            reaction: None,
            delivered: None,
            untaken: false,
            contents: Vec::new(),
            imitated: None,
        };
        let response = Response {
            fields,
            elapsed: Duration::ZERO,
            effects: None,
            matched: Vec::new(),
            out_of_memory: None,
            thrashed: None,
            start: Instant::now(),
            events: Vec::new(),
            infra: None,
            platform: Vec::new(),
        };
        Ok((sub, response))
    }
}
