# 0033. GraphQL in the DSL

- **Status:** Accepted; the response line is `expect response with …`, by [0040](0040-make-the-dsl-s-syntax-consistent.md)
- **Date:** 2026-10-31
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0012](0012-syntax-of-the-dsl-version-1.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [0021](0021-effects-in-the-dsl.md),
  [0026](0026-write-protocol-adapters-in-rust-as-two-way-codecs.md), [0028](0028-generate-structured-and-invalid-input.md),
  [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

GraphQL is the second protocol ADR 0003 names, and the one a user needs before the framework is of use at
work, for a service that serves GraphQL. The corpus entry [`projects`](../../corpus/projects/SPEC.md) is
the worked example: projects and tasks served by Apollo Server, with six bugs. To find them, a
specification must be able to:

1. **send an operation**, with its selection and its variables, including two fields of the same name
   under two aliases (`alias-cache`);
2. **send a header**: the viewer is named by `Authorization` (every bug), and one bug is in what happens
   without it (`anonymous-viewer`);
3. **check `data` and `errors` together**, an error by its `path` and its `extensions.code`
   (`assignee-email-leak`, `error-code`), and a field nested in a mutation's result (`stale-payload`);
4. **notice an error that leaves `data` as it should be**: in `orphan-tasks` and `assignee-email-leak` the
   service's `data` is exactly the correct service's, and only `errors` differs;
5. **check the HTTP status**, which a GraphQL server uses for a request it refuses before executing it
   (`401`, and `400` for a document or variables it cannot use).

GraphQL adds what HTTP did not have: a document that the schema can check before anything runs, and a
response whose shape follows from the document. [ADR 0032](0032-declare-a-protocol-s-request-form-fields-and-settings-as-data.md)
(proposed) settles how a protocol declares its form, and this record fills it in for GraphQL.

## Options considered

1. **Where the document is written.**
   - (a) **In the action**, as a constant in the request line's head. The reader sees what is asked for
     where the answer is checked.
   - (b) In `.graphql` files, named by operation name in the action (`request graphql Withdraw …`). Many
     projects keep such files for code generation, but a reviewer must open a second file to see what a
     pattern is matched against. It can be added later as another kind of constant without changing (a).
2. **How the document is written in a `.pbt` file.** GraphQL uses braces everywhere, and in a string
   `{…}` interpolates.
   - (a) An ordinary string, with every brace written `\{`. Unreadable.
   - (b) **A raw text literal: `"""…"""`**, a literal of the language rather than of GraphQL: no escapes,
     no interpolation, and it may span lines. The indentation its lines have in common is removed, and so
     are a first and a last line that are blank, as in GraphQL's own block strings. It is allowed wherever
     a text literal is, so a text body full of braces can use it too.
   - (c) GraphQL syntax read by the DSL's parser. Ruled out by ADR 0026: an adapter never gets the parser.
3. **How values reach the operation.**
   - (a) Interpolation into the document. The document would be unknown until it runs, so it could not be
     checked against the schema, and values would bypass GraphQL's own typing and escaping.
   - (b) **Variables only**: `with variables {…}`, a JSON object built from the arguments, as a body is.
     This is how GraphQL means values to be passed.
4. **Response fields.** `data` and `errors`, as ADR 0012 sketched, and `status` and `headers` from HTTP
   beneath (ADR 0032, layering).
   - For `errors` left out of an `expect` line: (a) not checked, as any field; or (b) **`[]`**, as
     ADR 0032 allows an adapter to declare. With (a), `orphan-tasks` and `assignee-email-leak` pass every
     line that states only `data`, which is how most lines would be written. A reader takes
     `expect data {"task": null}` to mean that the task is `null` and nothing went wrong.
   - To state some errors without all of them, a list pattern needs what an object pattern has had since
     ADR 0015: (a) **a list pattern ending in `...`** matches a list that starts with those elements, so
     `errors [...]` is any errors at all, and `errors [{"path": ["addTask"], ...}, ...]` is a first error
     at `addTask`. It holds for every JSON pattern, not only GraphQL's.
5. **The schema.**
   - (a) None: documents are only parsed.
   - (b) **A `schema` setting naming an SDL file**, optional. With it, a document is validated against the
     schema when the specification is loaded, the variables object against the document's variables, and
     `data` patterns against the document's selection (ADR 0032's shapes): a misspelt field, a field that
     is not selected, and a missing required variable are reported with their place in the file.
   - (c) Introspection of the running service. `pbt check` runs nothing, so it cannot use it.
6. **The library that reads GraphQL.** (a) **`apollo-compiler`**: parses and validates documents against
   a schema, with places in the source for every diagnostic, MIT or Apache-2.0, maintained by Apollo.
   (b) `graphql-parser`: parses only, so validation would be the project's to write and keep current with
   the GraphQL specification.

## Decision

1a, 2b, 3b, 4b with the list pattern, 5b and 6a.

### The protocol

- **Request**: `request graphql <document> on <port> [with variables <object>, headers <object>]`. The
  document is a constant: a text literal, normally `"""…"""`, holding exactly one operation (a query or a
  mutation) and any fragments it uses. `headers` is ADR 0031's field (option 9a), introduced by whichever
  of the two records is accepted first.
- **On the wire**: `POST` to the endpoint, with `Content-Type: application/json`, `Accept:
  application/graphql-response+json, application/json`, the headers given, and the body
  `{"query": <document>, "variables": <object>}`, without `variables` when none are given. This is the
  GraphQL-over-HTTP specification, and what Apollo Server, GraphQL Yoga and others accept.
- **Response fields**:

  | Field | Type | Left out of `expect` |
  |---|---|---|
  | `data` | a JSON value; `null` when the response has none | not checked |
  | `errors` | a JSON list; `[]` when the response has none | `[]` |
  | `status` | an integer, HTTP's | not checked |
  | `headers` | HTTP's (ADR 0031) | not checked |

  A response that is not JSON, or not an object with `data` or `errors`, is a `response` violation with
  what was received.
- **Settings**, in `protocol graphql { … }`: `endpoint`, the path, by default `"/graphql"`; `schema`, an
  SDL file relative to the specification, by default none.
- **Invalid variables** (ADR 0028) are sent as drawn; what the server answers, such as Apollo's `400` with
  `BAD_USER_INPUT`, is stated by a rule as for any invalid input.

### Worked example

From a specification of `projects` (abridged):

```text
protocol graphql {
  schema = "schema.graphql"
}

action get_task(viewer from viewers, task from task_ids) {
  request graphql """
    query($task: ID!) {
      task(id: $task) {
        title
        done
        project { openTasks }
      }
    }
  """ on api with variables {"task": task}, headers {"Authorization": "Bearer {viewer}"}
  // A task is visible while its project exists and belongs to the viewer.
  when task not in tasks                       -> expect data {"task": null}
  when tasks[task]["project"] not in owner     -> expect data {"task": null}
  when owner[tasks[task]["project"]] != viewer -> expect data {"task": null}
  otherwise                                    -> {
    expect data {"task": {
      "title": tasks[task]["title"],
      "done": tasks[task]["done"],
      "project": {"openTasks": open[tasks[task]["project"]]},
    }}
  }
}

action anonymous() {
  request graphql """query { me { name } }""" on api
  expect status 401, errors [{"extensions": {"code": "UNAUTHENTICATED"}, ...}]
}
```

`orphan-tasks` fails at `get_task`'s second rule: `data` is `{"task": null}`, as stated, but `errors` is
not `[]`. `assignee-email-leak` fails at a line that states the error it expects:

```text
expect data {"addTask": {"id": any id, "assignee": {"name": assignee, "email": null}, ...}},
  errors [{"path": ["addTask", "assignee", "email"], "extensions": {"code": "FORBIDDEN"}, ...}]
```

### Out of scope

- Subscriptions, which keep a connection open across actions (ADR 0026).
- A service that calls a GraphQL API: `expect graphql …` as an effect line (ADR 0021), and imitating a
  GraphQL dependency (ADR 0031). ADR 0032 already gives them their form; they need a rule for when two
  documents are the same, and come with a corpus entry that needs them.
- Operations in `.graphql` files, `GET` requests, batched operations, persisted queries and file uploads.
- Generators derived from the schema (the open question on schema import).

## Consequences

- A GraphQL specification is checked against its schema by `pbt check`, before any service runs.
- The adapter is the first layered one: it builds HTTP's request fields and reads HTTP's response fields,
  and touches no bytes. It is built on ADR 0026's interface, so HTTP moves onto that interface first.
- New in the language for every protocol: `"""…"""` literals, list patterns ending in `...`, and the
  `protocol` block.
- `apollo-compiler` becomes a dependency of the framework.
- A value that is an object or `null` depending on the state, such as each of two aliased fields, needs a
  rule for each combination, since the language has no conditional expression. `projects`' `two_projects`
  needs four. If that proves too verbose, it is a question of its own.
- The corpus entry's minimal cases count only steps; the shape comparison of ADR 0006 applies unchanged.
- If accepted, the question on the form of a request template is settled by ADR 0032, and ADR 0012's
  sketch for GraphQL becomes this record's form, with the document in a raw literal.
