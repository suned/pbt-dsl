//! The `graphql` protocol (ADR 0033): `do graphql <document> to <service>.<port> [with variables {…},
//! headers {…}]`, carried by HTTP, with the response fields `data`, `errors` (`[]` when an `expect` line
//! leaves it out), and HTTP's `status` and `headers`. Settings: `endpoint`, by default `/graphql`, and
//! `schema`, an SDL file. With a schema, a document is validated against it, its variables against the
//! request's, and the shape of `data` follows from its selection.
//!
//! A `subscription` document opens a subscription (ADR 0034), over `graphql-transport-ws` on a WebSocket at
//! `subscription_endpoint` (by default `endpoint`), with `init` as the `connection_init` payload. Its opening
//! has the fields `subscription`, the handle, and `errors`; each `next` is an event with `data` and
//! `errors`, and `error` or `complete` its end, with `errors`. Nothing acknowledges a subscription.

use apollo_compiler::ast;
use apollo_compiler::executable::{self, ExecutableDocument, Selection, SelectionSet};
use apollo_compiler::parser::LineColumn;
use apollo_compiler::validation::{DiagnosticList, Valid};
use apollo_compiler::{Node, Schema};
use serde_json::{Map, Value as Json, json};

use super::websocket::{Frame, WebSocket};
use super::{
    Adapter, Arg, CheckRequest, Checked, Declaration, Encoded, FieldType, HeadPart, Message, Place,
    Problem, Received, ResponseField, Session, SessionDeclaration, Setting, Settings, Shape, http,
};
use crate::value::Value;

pub struct Graphql {
    declaration: Declaration,
}

impl Graphql {
    pub fn new() -> Graphql {
        let field = |name: &str, ty, left_out| ResponseField {
            name: name.into(),
            ty,
            left_out,
        };
        Graphql {
            declaration: Declaration {
                name: "graphql".into(),
                head: vec![HeadPart::Slot {
                    name: "document".into(),
                    ty: FieldType::Text,
                    constant: true,
                }],
                request_fields: vec![
                    ("variables".into(), FieldType::Json),
                    ("headers".into(), FieldType::Headers),
                    ("init".into(), FieldType::Json),
                ],
                response_fields: vec![
                    field("data", FieldType::Json, None),
                    field("errors", FieldType::Json, Some(json!([]))),
                    field("status", FieldType::Integer, None),
                    field("headers", FieldType::Headers, None),
                ],
                settings: vec![
                    Setting {
                        name: "endpoint".into(),
                        file: false,
                        default: Some("/graphql".into()),
                    },
                    Setting {
                        name: "schema".into(),
                        file: true,
                        default: None,
                    },
                    Setting {
                        name: "subscriptions".into(),
                        file: false,
                        default: Some(TRANSPORT.into()),
                    },
                    Setting {
                        name: "subscription_endpoint".into(),
                        file: false,
                        default: None,
                    },
                ],
                beneath: Some("http".into()),
                session: Some(SessionDeclaration {
                    handle: "subscription".into(),
                    opening_fields: vec![
                        field("subscription", FieldType::Handle, None),
                        field("errors", FieldType::Json, Some(json!([]))),
                    ],
                    event_fields: vec![
                        field("data", FieldType::Json, None),
                        field("errors", FieldType::Json, Some(json!([]))),
                    ],
                    end_fields: vec![field("errors", FieldType::Json, Some(json!([])))],
                    acknowledged: false,
                }),
            },
        }
    }
}

/// The transport for subscriptions, and the WebSocket subprotocol it is spoken as.
const TRANSPORT: &str = "graphql-transport-ws";

/// The schema, if the settings name one and it is valid.
fn schema(settings: &Settings) -> Option<Result<Valid<Schema>, DiagnosticList>> {
    let sdl = settings.get("schema")?;
    Some(Schema::parse_and_validate(sdl, "schema.graphql").map_err(|e| e.errors))
}

/// The byte offset of a line and column (both from 1, columns in characters) in `text`.
fn offset(text: &str, at: LineColumn) -> usize {
    let line_start: usize = text
        .split_inclusive('\n')
        .take(at.line.saturating_sub(1))
        .map(str::len)
        .sum();
    let line = &text[line_start.min(text.len())..];
    line_start
        + line
            .char_indices()
            .nth(at.column.saturating_sub(1))
            .map_or(line.len(), |(i, _)| i)
}

/// The problems in `errors`, placed in the document.
fn document_problems(document: &str, errors: &DiagnosticList) -> Vec<Problem> {
    errors
        .iter()
        .map(|d| {
            let at = d.line_column_range().map_or(0..document.len(), |r| {
                offset(document, r.start)..offset(document, r.end)
            });
            let at = if at.is_empty() {
                at.start..(at.start + 1).min(document.len())
            } else {
                at
            };
            Problem {
                place: Place::Constant {
                    slot: "document".into(),
                    at,
                },
                message: d.error.to_string(),
            }
        })
        .collect()
}

/// An operation's type and its variables: each name, and whether it must be given.
struct Operation {
    kind: ast::OperationType,
    variables: Vec<(String, bool)>,
}

fn variables(vars: &[Node<ast::VariableDefinition>]) -> Vec<(String, bool)> {
    vars.iter()
        .map(|v| {
            let required = v.ty.is_non_null() && v.default_value.is_none();
            (v.name.to_string(), required)
        })
        .collect()
}

/// Checks the request's variables against the operation's.
fn check_variables(op: &Operation, request: &CheckRequest, problems: &mut Vec<Problem>) {
    let given = request.fields.iter().find(|(f, _)| *f == "variables");
    let required: Vec<&str> = op
        .variables
        .iter()
        .filter(|(_, r)| *r)
        .map(|(n, _)| n.as_str())
        .collect();
    match given {
        None if !required.is_empty() => problems.push(Problem {
            place: Place::Request,
            message: format!(
                "the document needs {}; add `with variables {{…}}`",
                super::names(required.iter().map(|n| format!("${n}")))
            ),
        }),
        None => {}
        Some((_, None)) => {}
        Some((_, Some(keys))) => {
            for key in keys {
                if !op.variables.iter().any(|(n, _)| n == key) {
                    let declared = op
                        .variables
                        .iter()
                        .map(|(n, _)| format!("${n}"))
                        .collect::<Vec<_>>();
                    problems.push(Problem {
                        place: Place::Field {
                            name: "variables".into(),
                            key: Some(key.to_string()),
                        },
                        message: if declared.is_empty() {
                            format!("the document declares no variables, so it has no `${key}`")
                        } else {
                            format!(
                                "the document declares no `${key}`; its variables are {}",
                                super::names(&declared)
                            )
                        },
                    });
                }
            }
            for n in &required {
                if !keys.contains(n) {
                    problems.push(Problem {
                        place: Place::Field {
                            name: "variables".into(),
                            key: None,
                        },
                        message: format!("the document's `${n}` is required, but it is not given"),
                    });
                }
            }
        }
    }
}

/// The shape of a field of type `ty` with the selection `set`.
fn shape(ty: &ast::Type, set: &SelectionSet, doc: &ExecutableDocument) -> Shape {
    let nullable = !ty.is_non_null();
    match ty {
        ast::Type::List(inner) | ast::Type::NonNullList(inner) => Shape::List {
            nullable,
            element: Box::new(shape(inner, set, doc)),
        },
        _ if set.selections.is_empty() => Shape::Leaf { nullable },
        _ => {
            let (fields, exact) = selection(set, doc);
            Shape::Object {
                nullable,
                fields,
                exact,
            }
        }
    }
}

/// The response keys a selection gives and their shapes, and whether every object has all of them: not
/// when a field may be skipped, or depends on the object's type.
fn selection(set: &SelectionSet, doc: &ExecutableDocument) -> (Vec<(String, Shape)>, bool) {
    let mut fields: Vec<(String, Shape)> = Vec::new();
    let mut exact = true;
    let conditional =
        |d: &executable::DirectiveList| d.get("skip").is_some() || d.get("include").is_some();
    let merge = |more: Vec<(String, Shape)>, fields: &mut Vec<(String, Shape)>| {
        for (k, s) in more {
            if !fields.iter().any(|(f, _)| *f == k) {
                fields.push((k, s));
            }
        }
    };
    for s in &set.selections {
        match s {
            Selection::Field(f) => {
                exact &= !conditional(&f.directives);
                let key = f.response_key().to_string();
                merge(
                    vec![(key, shape(f.ty(), &f.selection_set, doc))],
                    &mut fields,
                );
            }
            Selection::FragmentSpread(spread) => {
                let Some(fragment) = doc.fragments.get(&spread.fragment_name) else {
                    continue;
                };
                let (more, all) = selection(&fragment.selection_set, doc);
                exact &=
                    all && !conditional(&spread.directives) && fragment.selection_set.ty == set.ty;
                merge(more, &mut fields);
            }
            Selection::InlineFragment(inline) => {
                let (more, all) = selection(&inline.selection_set, doc);
                exact &= all
                    && !conditional(&inline.directives)
                    && inline.type_condition.as_ref().is_none_or(|t| *t == set.ty);
                merge(more, &mut fields);
            }
        }
    }
    (fields, exact)
}

impl Adapter for Graphql {
    fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    fn check_settings(&self, settings: &Settings) -> Vec<Problem> {
        let mut problems = Vec::new();
        if let Some(Err(errors)) = schema(settings) {
            let shown: Vec<String> = errors
                .iter()
                .take(3)
                .map(|d| match d.line_column_range() {
                    Some(r) => format!("line {}: {}", r.start.line, d.error),
                    None => d.error.to_string(),
                })
                .collect();
            problems.push(Problem {
                place: Place::Setting("schema".into()),
                message: format!("the schema is not valid: {}", shown.join("; ")),
            });
        }
        for name in ["endpoint", "subscription_endpoint"] {
            if let Some(path) = settings.get(name)
                && !path.starts_with('/')
            {
                problems.push(Problem {
                    place: Place::Setting(name.into()),
                    message: format!("`{name}` is a path, such as \"/graphql\""),
                });
            }
        }
        if let Some(t) = settings.get("subscriptions")
            && t != TRANSPORT
        {
            problems.push(Problem {
                place: Place::Setting("subscriptions".into()),
                message: format!(
                    "subscriptions are spoken as \"{TRANSPORT}\" for now; \"{t}\" is not supported"
                ),
            });
        }
        problems
    }

    fn check(&self, request: &CheckRequest, settings: &Settings) -> Checked {
        let document = request
            .constants
            .iter()
            .find(|(s, _)| *s == "document")
            .map_or("", |(_, d)| *d);
        let mut checked = Checked::default();
        let one_operation = |n: usize| match n {
            1 => None,
            0 => Some("the document has no operation; write a query or a mutation".to_string()),
            n => Some(format!(
                "the document has {n} operations; a request sends exactly one, so write one per action"
            )),
        };
        let whole = |message: String| Problem {
            place: Place::Constant {
                slot: "document".into(),
                at: 0..document.len(),
            },
            message,
        };
        let operation = match schema(settings) {
            // An invalid schema is reported once, at the setting.
            Some(Err(_)) => return checked,
            Some(Ok(schema)) => {
                match ExecutableDocument::parse_and_validate(&schema, document, "document") {
                    Err(with_errors) => {
                        checked.problems = document_problems(document, &with_errors.errors);
                        return checked;
                    }
                    Ok(doc) => {
                        if let Some(m) = one_operation(doc.operations.len()) {
                            checked.problems.push(whole(m));
                            return checked;
                        }
                        let op = doc.operations.iter().next().expect("one operation");
                        checked.shapes.push((
                            "data".into(),
                            Shape::Object {
                                nullable: true,
                                fields: selection(&op.selection_set, &doc).0,
                                exact: selection(&op.selection_set, &doc).1,
                            },
                        ));
                        Operation {
                            kind: op.operation_type,
                            variables: variables(&op.variables),
                        }
                    }
                }
            }
            None => match ast::Document::parse(document, "document") {
                Err(with_errors) => {
                    checked.problems = document_problems(document, &with_errors.errors);
                    return checked;
                }
                Ok(doc) => {
                    let ops: Vec<&Node<ast::OperationDefinition>> = doc
                        .definitions
                        .iter()
                        .filter_map(|d| match d {
                            ast::Definition::OperationDefinition(op) => Some(op),
                            _ => None,
                        })
                        .collect();
                    if let Some(m) = one_operation(ops.len()) {
                        checked.problems.push(whole(m));
                        return checked;
                    }
                    Operation {
                        kind: ops[0].operation_type,
                        variables: variables(&ops[0].variables),
                    }
                }
            },
        };
        // A subscription opens one, whose events have the shape its selection gives (ADR 0034).
        checked.opens = operation.kind == ast::OperationType::Subscription;
        if !checked.opens && request.fields.iter().any(|(f, _)| *f == "init") {
            checked.problems.push(Problem {
                place: Place::Field {
                    name: "init".into(),
                    key: None,
                },
                message:
                    "`init` is sent when a subscription opens; this document is not a subscription"
                        .into(),
            });
        }
        check_variables(&operation, request, &mut checked.problems);
        checked
    }

    fn encode(&self, args: &[(String, Arg)], settings: &Settings) -> Encoded {
        let mut body = Map::new();
        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            (
                "Accept".to_string(),
                "application/graphql-response+json, application/json".to_string(),
            ),
        ];
        for (name, arg) in args {
            match (name.as_str(), arg) {
                ("document", Arg::Text(d)) => {
                    body.insert("query".into(), Json::String(d.clone()));
                }
                ("variables", Arg::Json(v)) => {
                    body.insert("variables".into(), v.clone());
                }
                ("headers", Arg::Headers(h)) => headers.extend(h.iter().cloned()),
                _ => unreachable!("checked: a graphql request's fields"),
            }
        }
        let endpoint = settings.get("endpoint").unwrap_or("/graphql");
        Encoded::Lower(vec![
            ("METHOD".into(), Arg::Word("POST".into())),
            ("path".into(), Arg::Text(endpoint.into())),
            ("headers".into(), Arg::Headers(headers)),
            ("body".into(), Arg::Json(Json::Object(body))),
        ])
    }

    fn decode(&self, received: Received) -> Result<Vec<(String, Value)>, String> {
        let Received::Lower(fields) = received else {
            unreachable!("graphql is carried by http")
        };
        let get = |n: &str| fields.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
        let not_graphql = || {
            format!(
                "the response is not a GraphQL response, an object with `data` or `errors`: {}",
                http::describe(&fields)
            )
        };
        let Some(Value::Text(body)) = get("body") else {
            return Err(not_graphql());
        };
        let Ok(Json::Object(response)) = serde_json::from_str::<Json>(&body) else {
            return Err(not_graphql());
        };
        if !response.contains_key("data") && !response.contains_key("errors") {
            return Err(not_graphql());
        }
        let data = response.get("data").cloned().unwrap_or(Json::Null);
        let errors = response.get("errors").cloned().unwrap_or(json!([]));
        Ok(vec![
            ("data".into(), Value::Text(data.to_string())),
            ("errors".into(), Value::Text(errors.to_string())),
            ("status".into(), get("status").unwrap_or(Value::Null)),
            (
                "headers".into(),
                get("headers").unwrap_or(Value::Object(Default::default())),
            ),
        ])
    }

    fn open(&self, args: &[(String, Arg)], settings: &Settings) -> Box<dyn Session> {
        let mut payload = Map::new();
        let mut headers = Vec::new();
        let mut init = None;
        for (name, arg) in args {
            match (name.as_str(), arg) {
                ("document", Arg::Text(d)) => {
                    payload.insert("query".into(), Json::String(d.clone()));
                }
                ("variables", Arg::Json(v)) => {
                    payload.insert("variables".into(), v.clone());
                }
                ("headers", Arg::Headers(h)) => headers.extend(h.iter().cloned()),
                ("init", Arg::Json(v)) => init = Some(v.clone()),
                _ => unreachable!("checked: a graphql request's fields"),
            }
        }
        let path = settings
            .get("subscription_endpoint")
            .or(settings.get("endpoint"))
            .unwrap_or("/graphql");
        let (socket, upgrade) = WebSocket::handshake(path, TRANSPORT, &headers);
        let mut init_message = json!({"type": "connection_init"});
        if let Some(i) = init {
            init_message["payload"] = i;
        }
        Box::new(Subscription {
            socket,
            upgrade: Some(upgrade),
            init: init_message.to_string(),
            subscribe: json!({"id": ID, "type": "subscribe", "payload": payload}).to_string(),
            acknowledged: false,
            ended: false,
        })
    }
}

/// The id of the one operation on each WebSocket: each subscription has a connection of its own
/// (ADR 0034).
const ID: &str = "1";

/// A subscription over `graphql-transport-ws`: upgrade, `connection_init`, and once the service
/// acknowledges the connection, `subscribe`.
struct Subscription {
    socket: WebSocket,
    upgrade: Option<Vec<u8>>,
    init: String,
    subscribe: String,
    /// Whether the service has acknowledged the connection, and `subscribe` been sent.
    acknowledged: bool,
    ended: bool,
}

/// An `errors` list of one error, for an end that is not GraphQL's own.
fn error(message: &str, code: Option<Json>) -> Value {
    let mut e = json!({ "message": message });
    if let Some(code) = code {
        e["extensions"] = json!({ "code": code });
    }
    Value::Text(Json::Array(vec![e]).to_string())
}

impl Subscription {
    fn end(&mut self, errors: Value) -> Message {
        self.ended = true;
        Message::End(vec![("errors".into(), errors)])
    }

    /// What a message of `graphql-transport-ws` means.
    fn message(&mut self, text: &str) -> Option<Message> {
        let Ok(Json::Object(m)) = serde_json::from_str::<Json>(text) else {
            return Some(self.end(error(
                &format!("the service sent a message that is not graphql-transport-ws: {text}"),
                None,
            )));
        };
        let kind = m.get("type").and_then(Json::as_str).unwrap_or("");
        let ours = m.get("id").and_then(Json::as_str) == Some(ID);
        let payload = m.get("payload").cloned().unwrap_or(Json::Null);
        match kind {
            "connection_ack" if !self.acknowledged => {
                self.acknowledged = true;
                Some(Message::Send(self.socket.text(&self.subscribe)))
            }
            "connection_ack" => None,
            "ping" => Some(Message::Send(
                self.socket.text(&json!({"type": "pong"}).to_string()),
            )),
            "pong" => None,
            "next" if ours => {
                let data = payload.get("data").cloned().unwrap_or(Json::Null);
                let errors = payload.get("errors").cloned().unwrap_or(json!([]));
                Some(Message::Event(vec![
                    ("data".into(), Value::Text(data.to_string())),
                    ("errors".into(), Value::Text(errors.to_string())),
                ]))
            }
            "error" if ours => Some(self.end(Value::Text(payload.to_string()))),
            "complete" if ours => Some(self.end(Value::Text("[]".into()))),
            _ => Some(self.end(error(
                &format!("the service sent a message the subscription does not expect: {text}"),
                None,
            ))),
        }
    }
}

impl Session for Subscription {
    fn start(&mut self) -> Vec<u8> {
        self.upgrade.take().unwrap_or_default()
    }

    fn read(&mut self, bytes: &[u8]) -> Vec<Message> {
        let mut out = Vec::new();
        for frame in self.socket.read(bytes) {
            if self.ended {
                break;
            }
            let m = match frame {
                Frame::Upgraded => Some(Message::Send(self.socket.text(&self.init))),
                Frame::Refused { status } => Some(self.end(error(
                    &format!("the service refused the WebSocket with HTTP {status}"),
                    Some(json!(status)),
                ))),
                Frame::Text(text) => self.message(&text),
                Frame::Binary(_) => Some(self.end(error(
                    "the service sent a binary message, which graphql-transport-ws does not have",
                    None,
                ))),
                Frame::Close { code, reason } => Some(self.end(error(
                    &format!("the service closed the WebSocket: {reason}"),
                    code.map(|c| json!(c)),
                ))),
                Frame::Send(bytes) => Some(Message::Send(bytes)),
                Frame::Broken(why) => Some(self.end(error(&why, None))),
            };
            out.extend(m);
        }
        out
    }

    fn closed(&mut self) -> Vec<Message> {
        if self.ended {
            return Vec::new();
        }
        vec![self.end(error("the service closed the connection", None))]
    }

    fn close(&mut self) -> Vec<u8> {
        if self.ended {
            return Vec::new();
        }
        self.socket
            .text(&json!({"id": ID, "type": "complete"}).to_string())
    }

    fn disconnect(&mut self) -> Vec<u8> {
        self.ended = true;
        self.socket.close(1001, "")
    }

    fn expired(&mut self) -> Option<Message> {
        if self.ended || self.acknowledged {
            return None;
        }
        Some(self.end(error(
            "the service did not acknowledge the connection: no `connection_ack` came",
            None,
        )))
    }

    fn opened(&self, handle: Value) -> Vec<(String, Value)> {
        vec![
            ("subscription".into(), handle),
            ("errors".into(), Value::Text("[]".into())),
        ]
    }

    fn refused(
        &self,
        events: &[Vec<(String, Value)>],
        end: &[(String, Value)],
    ) -> Vec<(String, Value)> {
        // A server that resolves a subscription's root field to an error sends it as an event and then
        // completes, as Apollo Server does; one that refuses before it runs sends `error`. Either way the
        // errors are the refusal's.
        let mut errors = Vec::new();
        for fields in events.iter().map(Vec::as_slice).chain([end]) {
            if let Some((_, Value::Text(t))) = fields.iter().find(|(n, _)| n == "errors")
                && let Ok(Json::Array(list)) = serde_json::from_str::<Json>(t)
            {
                errors.extend(list);
            }
        }
        vec![
            ("subscription".into(), Value::Null),
            (
                "errors".into(),
                Value::Text(Json::Array(errors).to_string()),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = "type Query { me: User!, task(id: ID!): Task }\n\
        type User { name: String!, email: String }\n\
        type Task { id: ID!, tags: [String!]!, owner: User! }";

    fn settings() -> Settings {
        Settings(
            [("schema".to_string(), SCHEMA.to_string())]
                .into_iter()
                .collect(),
        )
    }

    fn check(document: &str, variables: Option<Vec<&str>>) -> Checked {
        let mut fields = Vec::new();
        if let Some(keys) = variables {
            fields.push(("variables", Some(keys)));
        }
        Graphql::new().check(
            &CheckRequest {
                constants: vec![("document", document)],
                fields,
            },
            &settings(),
        )
    }

    #[test]
    fn a_misspelt_field_is_placed_in_the_document() {
        let doc = "query {\n  me { nmae }\n}";
        let checked = check(doc, None);
        let placed = checked.problems.iter().any(|p| {
            matches!(&p.place, Place::Constant { at, .. } if &doc[at.clone()] == "nmae")
                && p.message.contains("nmae")
        });
        assert!(placed, "{:?}", checked.problems);
    }

    #[test]
    fn variables_are_checked_by_name() {
        let doc = "query($id: ID!) { task(id: $id) { id } }";
        assert!(check(doc, Some(vec!["id"])).problems.is_empty());
        let checked = check(doc, Some(vec!["idd"]));
        assert_eq!(checked.problems.len(), 2, "{:?}", checked.problems);
        assert!(!check(doc, None).problems.is_empty());
    }

    #[test]
    fn data_has_the_shape_of_the_selection() {
        let doc = "query { me { name } t: task(id: 1) { tags owner { ...F } } }\n\
                   fragment F on User { email }";
        let checked = check(doc, None);
        assert!(checked.problems.is_empty(), "{:?}", checked.problems);
        let leaf = |nullable| Shape::Leaf { nullable };
        assert_eq!(
            checked.shapes,
            vec![(
                "data".to_string(),
                Shape::Object {
                    nullable: true,
                    exact: true,
                    fields: vec![
                        (
                            "me".into(),
                            Shape::Object {
                                nullable: false,
                                exact: true,
                                fields: vec![("name".into(), leaf(false))]
                            }
                        ),
                        (
                            "t".into(),
                            Shape::Object {
                                nullable: true,
                                exact: true,
                                fields: vec![
                                    (
                                        "tags".into(),
                                        Shape::List {
                                            nullable: false,
                                            element: Box::new(leaf(false))
                                        }
                                    ),
                                    (
                                        "owner".into(),
                                        Shape::Object {
                                            nullable: false,
                                            exact: true,
                                            fields: vec![("email".into(), leaf(true))]
                                        }
                                    ),
                                ]
                            }
                        ),
                    ]
                }
            )]
        );
    }

    #[test]
    fn one_operation_and_a_subscription_opens_one() {
        assert!(
            !check("query A { me { name } } query B { me { name } }", None)
                .problems
                .is_empty()
        );
        let no_schema = |doc: &str, fields: Vec<(&'static str, Option<Vec<&'static str>>)>| {
            Graphql::new().check(
                &CheckRequest {
                    constants: vec![("document", doc)],
                    fields,
                },
                &Settings::default(),
            )
        };
        let query = no_schema("query { a }", Vec::new());
        assert!(query.problems.is_empty() && !query.opens);
        let subscription = no_schema("subscription { a }", vec![("init", None)]);
        assert!(subscription.problems.is_empty() && subscription.opens);
        let init = no_schema("query { a }", vec![("init", None)]);
        assert_eq!(
            init.problems[0].place,
            Place::Field {
                name: "init".into(),
                key: None
            }
        );
        assert!(!no_schema("query { a ", Vec::new()).problems.is_empty());
    }

    /// A message of `graphql-transport-ws`, in a frame as a service sends it.
    fn from_service(message: Json) -> Vec<u8> {
        let text = message.to_string();
        let mut out = vec![0x81];
        if text.len() < 126 {
            out.push(text.len() as u8);
        } else {
            out.push(126);
            out.extend_from_slice(&(text.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(text.as_bytes());
        out
    }

    /// The text of a frame the client sent.
    fn sent(frame: &[u8]) -> Json {
        let (len, at) = match frame[1] & 0x7f {
            126 => (u16::from_be_bytes([frame[2], frame[3]]) as usize, 8),
            n => (n as usize, 6),
        };
        let mask = &frame[at - 4..at];
        let text: Vec<u8> = frame[at..at + len]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        serde_json::from_slice(&text).unwrap()
    }

    fn subscription() -> Box<dyn Session> {
        let mut settings = Settings::default();
        settings.0.insert("endpoint".into(), "/api".into());
        Graphql::new().open(
            &[
                ("document".into(), Arg::Text("subscription { a }".into())),
                ("variables".into(), Arg::Json(json!({"room": "r"}))),
                (
                    "init".into(),
                    Arg::Json(json!({"authorization": "Bearer ada"})),
                ),
            ],
            &settings,
        )
    }

    const UPGRADED: &[u8] = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n";

    #[test]
    fn a_subscription_initialises_then_subscribes() {
        let mut s = subscription();
        let upgrade = String::from_utf8(s.start()).unwrap();
        assert!(upgrade.starts_with("GET /api HTTP/1.1\r\n"));
        assert!(upgrade.contains("Sec-WebSocket-Protocol: graphql-transport-ws\r\n"));

        let Message::Send(init) = &s.read(UPGRADED)[0] else {
            panic!("connection_init")
        };
        assert_eq!(
            sent(init),
            json!({"type": "connection_init", "payload": {"authorization": "Bearer ada"}})
        );
        let Message::Send(subscribe) = &s.read(&from_service(json!({"type": "connection_ack"})))[0]
        else {
            panic!("subscribe")
        };
        assert_eq!(
            sent(subscribe),
            json!({"id": "1", "type": "subscribe", "payload": {"query": "subscription { a }", "variables": {"room": "r"}}})
        );
        let Message::Send(pong) = &s.read(&from_service(json!({"type": "ping"})))[0] else {
            panic!("pong")
        };
        assert_eq!(sent(pong), json!({"type": "pong"}));

        let next = json!({"id": "1", "type": "next", "payload": {"data": {"a": 1}}});
        assert_eq!(
            s.read(&from_service(next)),
            [Message::Event(vec![
                ("data".into(), Value::Text("{\"a\":1}".into())),
                ("errors".into(), Value::Text("[]".into())),
            ])]
        );
        assert_eq!(sent(&s.close()), json!({"id": "1", "type": "complete"}));
        assert_eq!(
            s.read(&from_service(json!({"id": "1", "type": "complete"}))),
            [Message::End(vec![(
                "errors".into(),
                Value::Text("[]".into())
            )])]
        );
        assert!(s.close().is_empty());
        assert!(s.closed().is_empty());
    }

    #[test]
    fn a_refusal_gathers_the_errors_sent_before_the_end() {
        let mut s = subscription();
        s.start();
        s.read(UPGRADED);
        s.read(&from_service(json!({"type": "connection_ack"})));
        let error = json!({"message": "no", "extensions": {"code": "FORBIDDEN"}});
        let next = json!({"id": "1", "type": "next", "payload": {"data": null, "errors": [error]}});
        let Message::Event(event) = &s.read(&from_service(next))[0] else {
            panic!("an event")
        };
        let Message::End(end) = &s.read(&from_service(json!({"id": "1", "type": "complete"})))[0]
        else {
            panic!("the end")
        };
        let fields = s.refused(std::slice::from_ref(event), end);
        assert_eq!(fields[0], ("subscription".into(), Value::Null));
        assert_eq!(
            fields[1],
            ("errors".into(), Value::Text(json!([error]).to_string()))
        );
        assert_eq!(
            s.opened(Value::Handle("subscription".into(), 0))[0].1,
            Value::Handle("subscription".into(), 0)
        );
    }

    #[test]
    fn an_unacknowledged_connection_is_refused_and_a_disconnect_closes_the_websocket() {
        let mut s = subscription();
        s.start();
        s.read(UPGRADED);
        let Some(Message::End(end)) = s.expired() else {
            panic!("the end")
        };
        assert!(
            matches!(&end[0].1, Value::Text(t) if t.contains("connection_ack")),
            "{end:?}"
        );

        let mut s = subscription();
        s.start();
        s.read(UPGRADED);
        s.read(&from_service(json!({"type": "connection_ack"})));
        assert_eq!(s.expired(), None);
        let close = s.disconnect();
        assert_eq!(close[0], 0x88);
        assert!(s.close().is_empty());
    }

    #[test]
    fn a_closed_websocket_ends_the_subscription() {
        let mut s = subscription();
        s.start();
        s.read(UPGRADED);
        let mut close = vec![0x88, 11];
        close.extend_from_slice(&4403u16.to_be_bytes());
        close.extend_from_slice(b"Forbidden");
        let Message::End(end) = &s.read(&close)[0] else {
            panic!("the end")
        };
        let errors: Json = match &end[0].1 {
            Value::Text(t) => serde_json::from_str(t).unwrap(),
            other => panic!("{other}"),
        };
        assert_eq!(errors[0]["extensions"]["code"], json!(4403));

        let mut refused = subscription();
        refused.start();
        let Message::End(end) =
            &refused.read(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")[0]
        else {
            panic!("the end")
        };
        assert!(matches!(&end[0].1, Value::Text(t) if t.contains("401")));
    }

    #[test]
    fn a_response_without_data_or_errors_is_not_graphql() {
        let lower = |body: &str| {
            Received::Lower(vec![
                ("status".into(), Value::Num(200)),
                ("headers".into(), Value::Object(Default::default())),
                ("body".into(), Value::Text(body.into())),
            ])
        };
        let g = Graphql::new();
        assert!(g.decode(lower("{}")).is_err());
        assert!(g.decode(lower("<html>")).is_err());
        let fields = g.decode(lower(r#"{"data": {"a": 1}}"#)).unwrap();
        assert_eq!(fields[1], ("errors".into(), Value::Text("[]".into())));
    }
}
