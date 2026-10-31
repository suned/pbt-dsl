# projects

Projects and tasks over GraphQL, served by [Apollo Server](https://www.apollographql.com/docs/apollo-server)
on Node. It exercises what the other entries do not: a GraphQL API. Every planted bug shows only to a
specification that sends GraphQL operations and checks what comes back in GraphQL's terms: a field under
an alias, a field that is `null` alongside an error naming its path, an error with no visible change in
`data`, a nested field of a mutation's result, an error's code, or the HTTP status of a request refused
before it is executed. Checking only `data`, or only the HTTP status, misses most of them.

## Interface

The service answers GraphQL over HTTP at `/graphql`: `POST` with a JSON body `{"query": <document>,
"variables": <object>}` and `Content-Type: application/json`. The schema, in
[`schema.graphql`](schema.graphql):

```graphql
type Query {
  me: User!
  project(id: ID!): Project
  task(id: ID!): Task
}

type Mutation {
  setEmail(email: String!): User!
  createProject(name: String!): Project!
  addTask(projectId: ID!, title: String!, assignee: String!): Task!
  completeTask(id: ID!): Task!
  deleteProject(id: ID!): ID!
}

type User {
  name: String!
  email: String
}

type Project {
  id: ID!
  name: String!
  owner: User!
  openTasks: Int!
}

type Task {
  id: ID!
  title: String!
  done: Boolean!
  assignee: User!
  project: Project!
}
```

A response is JSON with `data`, `errors`, or both, as the GraphQL specification describes. An error's
`message` and `locations` are not part of this contract; its `path` and its `extensions.code` are.

## Users

There are no accounts. Every request names its **viewer** with the header `Authorization: Bearer <name>`,
where the name is 1 to 16 lowercase ASCII letters. A user is just a name: any name may be a viewer or an
assignee, and has no email until it sets one.

A request without that header, or with a value of another form, is refused before it is executed: `401`,
with one error whose code is `UNAUTHENTICATED`, and no `data`.

## Fields

| Field | Result |
|---|---|
| `me` | the viewer |
| `project(id)` | the project, if the viewer owns it; otherwise `null`, with no error |
| `task(id)` | the task, if it is in a project the viewer owns; otherwise `null`, with no error |
| `setEmail(email)` | sets the viewer's email, and returns the viewer |
| `createProject(name)` | a new project owned by the viewer, with no tasks |
| `addTask(projectId, title, assignee)` | a new open task in the project, assigned to the user named `assignee` |
| `completeTask(id)` | marks the task done, and returns it; a task already done is returned as it is |
| `deleteProject(id)` | deletes the project and every task in it, and returns its id |
| `User.email` | the user's email, or `null` if they have none, when the user is the viewer. Anyone else's email is refused: `null`, with a `FORBIDDEN` error at its path |
| `Project.owner` | the user who created the project |
| `Project.openTasks` | the number of tasks in the project that are not done |
| `Task.assignee`, `Task.project` | the user it is assigned to, and the project it is in |

Ids are text chosen by the service, and never reused. Every field reflects the state after the mutation
that returns it, including fields nested in the mutation's result.

## Errors

A mutation that is refused returns `null` for its field (so `data` is `null`, since every mutation's result
is non-null), with one error at its path:

| Code | When |
|---|---|
| `NOT_FOUND` | `addTask`'s or `deleteProject`'s project is not one the viewer owns, or `completeTask`'s task is not in such a project |
| `BAD_USER_INPUT` | a name or a title is empty, a name is longer than 50 characters, a title or an email is longer than 100, or an assignee is not a user name; lengths are in characters |

`NOT_FOUND` is checked before `BAD_USER_INPUT`.

A document that is not valid GraphQL, does not match the schema, or has variables of the wrong type is
refused with `400` by Apollo Server itself, as for any Apollo service; the corpus plants no bugs there.

## State

Users' emails, projects and tasks, in memory. A fresh process has none.

## Variants

| Variant | Bug |
|---|---|
| `correct` | none |
| `alias-cache` | `project` is cached for the request by the field's name rather than its arguments, so an operation that asks for two projects under two aliases gets the first one twice |
| `assignee-email-leak` | `Task.assignee` loads the user with their email, and `User.email` returns a loaded email without checking who asks, so a task's assignee shows another user's email, without the `FORBIDDEN` error |
| `orphan-tasks` | `deleteProject` leaves the project's tasks behind, so `task` finds one; its `project` is then `null`, which the schema forbids, so the task is `null` anyway, with an error that should not be there |
| `stale-payload` | `completeTask` counts the project's open tasks before it marks the task done, so `project { openTasks }` in its result is one too high |
| `error-code` | `addTask` for a project the viewer does not own throws a plain error, which Apollo reports as `INTERNAL_SERVER_ERROR` instead of `NOT_FOUND` |
| `anonymous-viewer` | a request without an `Authorization` header is executed as the user `dev`, a leftover from development |

## Running

```sh
devbox run -- npm ci --prefix corpus/projects
devbox run -- node corpus/projects/server.js --port 8080 --variant correct
```
