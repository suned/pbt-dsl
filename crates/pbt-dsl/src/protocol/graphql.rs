//! The `graphql` protocol (ADR 0033): `request graphql <document> on <port> [with variables {…},
//! headers {…}]`, carried by HTTP, with the response fields `data`, `errors` (`[]` when an `expect` line
//! leaves it out), and HTTP's `status` and `headers`. Settings: `endpoint`, by default `/graphql`, and
//! `schema`, an SDL file. With a schema, a document is validated against it, its variables against the
//! request's, and the shape of `data` follows from its selection.

use apollo_compiler::ast;
use apollo_compiler::executable::{self, ExecutableDocument, Selection, SelectionSet};
use apollo_compiler::parser::LineColumn;
use apollo_compiler::validation::{DiagnosticList, Valid};
use apollo_compiler::{Node, Schema};
use serde_json::{Map, Value as Json, json};

use super::{
    Adapter, Arg, CheckRequest, Checked, Declaration, Encoded, FieldType, HeadPart, Place, Problem,
    Received, ResponseField, Setting, Settings, Shape, http,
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
                ],
                beneath: Some("http".into()),
            },
        }
    }
}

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
        let endpoint = settings.get("endpoint").unwrap_or("/graphql");
        if !endpoint.starts_with('/') {
            problems.push(Problem {
                place: Place::Setting("endpoint".into()),
                message: "the endpoint is a path, such as \"/graphql\"".into(),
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
        if operation.kind == ast::OperationType::Subscription {
            checked.problems.push(whole(
                "subscriptions are not supported yet; a request is a query or a mutation (ADR 0033)".into(),
            ));
            checked.shapes.clear();
            return checked;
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
    fn one_operation_and_no_subscriptions() {
        assert!(
            !check("query A { me { name } } query B { me { name } }", None)
                .problems
                .is_empty()
        );
        let no_schema = |doc: &str| {
            Graphql::new().check(
                &CheckRequest {
                    constants: vec![("document", doc)],
                    fields: Vec::new(),
                },
                &Settings::default(),
            )
        };
        assert!(no_schema("query { a }").problems.is_empty());
        assert!(!no_schema("subscription { a }").problems.is_empty());
        assert!(!no_schema("query { a ").problems.is_empty());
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
