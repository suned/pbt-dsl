// Notes kept for each user in a DynamoDB table (SPEC.md). The gateway in front of the service names the user
// in `X-User`.
service notes {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}"]
  env AWS_ENDPOINT_URL = "http://{dynamodb}"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  env NOTES_TABLE = "{dynamodb.table}"
  env PAGE_SIZE = "2"
  ready_timeout = 20s

  platform server {
    port api = 8080
  }
}

// DynamoDB, run from DynamoDB Local's image: its own behaviour, nothing the framework chooses. It reports to
// AWS when it starts unless told not to, and a VM has no way out.
dependency dynamodb {
  run "amazon/dynamodb-local@sha256:7c1ce43fddc5d38ce68bbdab7e0ea9df6844a85a3df9b5c905da918c1c276625" at "dynamodb.test:8000"
  command = ["java", "-jar", "DynamoDBLocal.jar", "-inMemory", "-disableTelemetry", "-port", "8000"]
  ready_timeout = 30s

  // Creates the table, with a generated name, with the AWS CLI.
  setup {
    image = "amazon/aws-cli@sha256:f0dcd994da5c36ab09becf4259bba4c45ed4ecfd03d51c701912f4d8425b2d49"
    layer "setup" at "/setup"
    command = ["sh", "/setup/create.sh", "http://{dynamodb}"]

    output table
  }
}

// Every note's text, by its user and id.
state notes = empty map

// Two users and three ids, so that notes meet and a user's notes fill more than a page of two. SPEC.md
// allows any id of /[A-Za-z0-9_-]{1,64}/; with these three, a user's notes are listed in this order.
random users = "ada" or "bob"
random ids = "a" or "b" or "c"
random texts = text matching /[a-z ]{0,8}/
random imports = list of {"id": ids, "text": texts} unique by "id" with length between 1 and 3

// A user's note is created once; a second note with its id is refused, and the first left as it is.
action create(user from users, id from ids, content from texts) {
  do http POST "/notes" to notes.api with headers {"X-User": user}, body {"id": id, "text": content}
  when {"user": user, "id": id} in notes -> {
    expect response with status 409, body {"error": "exists"}
  }
  otherwise                              -> {
    expect response with status 201, body {"id": id, "text": content}
    afterwards notes[{"user": user, "id": id}] becomes content
  }
}

// An import writes every note, replacing any with the same id.
action import(user from users, batch from imports) {
  do http POST "/notes/import" to notes.api with headers {"X-User": user}, body {"notes": batch}
  expect response with status 200, body {"imported": count(batch)}
  for each n in batch {
    afterwards notes[{"user": user, "id": n["id"]}] becomes n["text"]
  }
}

action get(user from users, id from ids) {
  do http GET "/notes/{id}" to notes.api with headers {"X-User": user}
  when {"user": user, "id": id} in notes -> {
    expect response with status 200, body {"id": id, "text": notes[{"user": user, "id": id}]}
  }
  otherwise                              -> {
    expect response with status 404, body {"error": "not_found"}
  }
}

// Every note of the user, however many pages of the table that takes.
action list(user from users) {
  do http GET "/notes" to notes.api with headers {"X-User": user}
  expect response with
    status 200,
    body {
      "notes": [
        {
          "id": i,
          "text": notes[{"user": user, "id": i}],
        } for each i in ["a", "b", "c"] if {"user": user, "id": i} in notes
      ],
    }
}

// Without a user named by the gateway, nothing is answered.
action anonymous() {
  do http GET "/notes" to notes.api
  expect response with status 401, body {"error": "unauthorized"}
}

// Another service writes a note into the shared table, as it is: the user, the id and the text. DynamoDB
// Local wants a signature, and checks none.
action write_elsewhere(user from users, id from ids, content from texts) {
  do http POST "/" to dynamodb with
    headers {
      "X-Amz-Target": "DynamoDB_20120810.PutItem",
      "Content-Type": "application/x-amz-json-1.0",
      "Authorization": "AWS4-HMAC-SHA256 Credential=test/20300101/eu-west-1/dynamodb/aws4_request, SignedHeaders=host, Signature=0",
    },
    body {
      "TableName": dynamodb.table,
      "Item": {"user": {"S": user}, "id": {"S": id}, "text": {"S": content}},
    }
  expect response with status 200
  afterwards notes[{"user": user, "id": id}] becomes content
}
