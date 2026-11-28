// A people service (ADR 0063): people are added, and asked after. It is tested on its own, and with the
// users service, which reaches it as a dependency imitated from this specification.
service people {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "people.js", "--port", "{api}"]

  platform server {
    port api = 8081
  }
}

state persons = empty set

random ids = "ada" or "bob"

action add(person from ids) {
  do http POST "/add" to people.api with body {"userId": person}
  expect response with status 200
  afterwards person in persons
}

action profile(person from ids) {
  do http POST "/profile" to people.api with body {"userId": person}
  when person in persons -> expect response with status 200, body {"found": true}
  otherwise              -> expect response with status 404
}
