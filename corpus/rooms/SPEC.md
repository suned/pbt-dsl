# rooms

Chat rooms over GraphQL, with a subscription to each room's messages, served by
[Apollo Server](https://www.apollographql.com/docs/apollo-server) and
[graphql-ws](https://the-guild.dev/graphql/ws) on Node. It exercises what the other entries do not: a
connection held open across actions, on which the service sends events that other requests cause. Every
planted bug answers every query and mutation correctly, and shows only in a subscription: who may open
one, which events reach it, what they say, and when it ends. A specification that checks only responses
passes them all.

## Interface

Queries and mutations are GraphQL over HTTP at `/graphql`, as in [`projects`](../projects/SPEC.md):
`POST` with a JSON body `{"query": <document>, "variables": <object>}`.

Subscriptions are GraphQL over a WebSocket at `/graphql`, with the subprotocol `graphql-transport-ws`: the
client sends `connection_init`, the service answers `connection_ack`, and the client sends `subscribe`
with the document and variables. The service then sends each event as `next`, and `complete` when the
subscription ends; the client sends `complete` to end it from its side.

The schema, in [`schema.graphql`](schema.graphql):

```graphql
type Query {
  room(id: ID!): Room
}

type Mutation {
  createRoom(name: String!): Room!
  post(room: ID!, text: String!): Message!
  edit(message: ID!, text: String!): Message!
  deleteRoom(room: ID!): Boolean!
}

type Subscription {
  messageChanged(room: ID!): Message!
}

type Room {
  id: ID!
  name: String!
}

type Message {
  id: ID!
  text: String!
}
```

A response, or a `next` message's payload, is JSON with `data`, `errors`, or both. An error's `message`
and `locations` are not part of this contract; its `path` and its `extensions.code` are.

## Users

There are no accounts. Every request names its **viewer**: `Authorization: Bearer <name>` on a request, or
`{"authorization": "Bearer <name>"}` as the `connection_init` payload of a WebSocket, where the name is 1
to 16 lowercase ASCII letters. A request without a viewer is refused with `401` and one error whose code is
`UNAUTHENTICATED`; a WebSocket without one is closed with code `4403` before any subscription.

## Fields

| Field | Result |
|---|---|
| `room(id)` | the room, if the viewer owns it; otherwise `null`, with no error |
| `createRoom(name)` | a new room owned by the viewer |
| `post(room, text)` | a new message in the room, which the viewer must own |
| `edit(message, text)` | changes the message's text, if the viewer owns its room, and returns it |
| `deleteRoom(room)` | deletes the room and its messages, and returns `true`; `false` if the viewer owns no such room |
| `messageChanged(room)` | a subscription to the room, which the viewer must own |

Ids are text chosen by the service, and never reused.

## Subscriptions

A subscription to a room hears of every message posted to it and every edit of one of its messages, after
the subscription is in effect: one `next` each, whose `data` is `{"messageChanged": {"id": …, "text": …}}`
with the message as it is after the change. A subscription hears of nothing else, and nothing after the
client completes it. Deleting a room ends every subscription to it with `complete`.

A subscription is in effect within 100 ms of `subscribe`. A message reaches every subscription within
100 ms of the request that changed it.

## Errors

A mutation that is refused returns `null` for its field (so `data` is `null`), with one error at its path:

| Code | When |
|---|---|
| `NOT_FOUND` | `post`'s room, or `edit`'s message's room, is not one the viewer owns |
| `BAD_USER_INPUT` | a name or a text is empty, a name is longer than 50 characters, or a text longer than 100; lengths are in characters |

`NOT_FOUND` is checked before `BAD_USER_INPUT`.

A subscription to a room the viewer does not own is refused: one `next` with `data` `null` and one error
at `messageChanged` with the code `NOT_FOUND`, then `complete`.

## State

Rooms and messages, in memory. A fresh process has none.

## Variants

| Variant | Bug |
|---|---|
| `correct` | none |
| `foreign-subscribe` | `messageChanged` checks that the room exists, not that the viewer owns it, so anyone can listen to another user's room |
| `first-missing` | a subscription drops the first event it should deliver |
| `heard-after-close` | completing a subscription does not stop it, so the client still hears of later messages |
| `double-delivery` | a viewer's second subscription to a room registers their first one again, so the first hears of every message twice |
| `stale-edit` | `edit` tells subscriptions about the message before it changes its text, so they hear the old text |
| `delete-keeps-open` | `deleteRoom` leaves the room's subscriptions open, so they never end |

## Running

```sh
devbox run -- npm ci --prefix corpus/rooms
devbox run -- node corpus/rooms/server.js --port 8080 --variant correct
```
