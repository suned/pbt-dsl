// Chat rooms over GraphQL, with a subscription to a room's messages, served by Apollo Server and graphql-ws
// (SPEC.md).
service rooms {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}"]
  ready_timeout = 20s

  platform server {
    port api = 4000
  }
}

protocol graphql {
  schema = "schema.graphql"
}

// Each room's owner, while it exists; every message's room; and the room each open subscription listens to.
state owner = empty map
state room_of = empty map
state listening = empty map

// Two users are enough: a room's owner and someone else.
random viewers = "ada" or "bob"
random room_names = text with length between 1 and 50
random texts = text with length between 1 and 100
random room_ids = one of owner or "none"
random message_ids = one of room_of or "none"
random subscriptions = one of listening

action create_room(viewer from viewers, name from room_names) {
  do graphql """
    mutation($name: String!) {
      createRoom(name: $name) { id name }
    }
  """ to rooms.api with variables {"name": name}, headers {"Authorization": "Bearer {viewer}"}
  expect response with
    status 200,
    data {"createRoom": {"id": any id where id not in owner, "name": name}}
  afterwards owner[id] becomes viewer
}

// A room is visible to its owner only.
action get_room(viewer from viewers, room from room_ids) {
  do graphql """
    query($room: ID!) {
      room(id: $room) { id }
    }
  """ to rooms.api with variables {"room": room}, headers {"Authorization": "Bearer {viewer}"}
  when room not in owner     -> expect response with status 200, data {"room": null}
  when owner[room] != viewer -> expect response with status 200, data {"room": null}
  otherwise                  -> expect response with status 200, data {"room": {"id": room}}
}

// A viewer may listen to their own rooms only. A subscription is in effect within 100ms.
action subscribe(viewer from viewers, room from room_ids) {
  do graphql """
    subscription($room: ID!) {
      messageChanged(room: $room) { id text }
    }
  """ to rooms.api with variables {"room": room}, init {"authorization": "Bearer {viewer}"}
  when room not in owner     -> {
    expect response within 100ms with
      errors [{"path": ["messageChanged"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  when owner[room] != viewer -> {
    expect response within 100ms with
      errors [{"path": ["messageChanged"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise                  -> {
    expect response within 100ms with subscription new s
    afterwards listening[s] becomes room
  }
}

// Every subscription to the room hears of a message, and no other.
action post(viewer from viewers, room from room_ids, body from texts) {
  do graphql """
    mutation($room: ID!, $text: String!) {
      post(room: $room, text: $text) { id text }
    }
  """ to rooms.api with
    variables {"room": room, "text": body},
    headers {"Authorization": "Bearer {viewer}"}
  when room not in owner     -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["post"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  when owner[room] != viewer -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["post"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise                  -> {
    expect response with
      status 200,
      data {"post": {"id": any id where id not in room_of, "text": body}}
    for each s in listening if listening[s] == room {
      expect event on s within 100ms with data {"messageChanged": {"id": id, "text": body}}
    }
    afterwards room_of[id] becomes room
  }
}

// Every subscription to the message's room hears of an edit, with the text after it.
action edit(viewer from viewers, message from message_ids, body from texts) {
  do graphql """
    mutation($message: ID!, $text: String!) {
      edit(message: $message, text: $text) { id text }
    }
  """ to rooms.api with
    variables {"message": message, "text": body},
    headers {"Authorization": "Bearer {viewer}"}
  when message not in room_of            -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["edit"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  when room_of[message] not in owner     -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["edit"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  when owner[room_of[message]] != viewer -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["edit"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise                              -> {
    expect response with status 200, data {"edit": {"id": message, "text": body}}
    for each s in listening if listening[s] == room_of[message] {
      expect event on s within 100ms with data {"messageChanged": {"id": message, "text": body}}
    }
  }
}

// Deleting a room ends every subscription to it.
action delete_room(viewer from viewers, room from room_ids) {
  do graphql """
    mutation($room: ID!) {
      deleteRoom(room: $room)
    }
  """ to rooms.api with variables {"room": room}, headers {"Authorization": "Bearer {viewer}"}
  when room not in owner     -> expect response with status 200, data {"deleteRoom": false}
  when owner[room] != viewer -> expect response with status 200, data {"deleteRoom": false}
  otherwise                  -> {
    expect response with status 200, data {"deleteRoom": true}
    for each s in listening if listening[s] == room {
      expect end on s within 100ms
    }
    afterwards room not in owner
  }
}

// After `do graphql close`, the subscription hears nothing more.
action unsubscribe(s from subscriptions) {
  do graphql close s
  afterwards s not in listening
}
