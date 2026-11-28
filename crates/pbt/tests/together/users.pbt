// A users service (ADR 0063): a signup adds the person to the people service, and a lookup asks it. The
// people service is imitated from its own specification, or runs live when a run names that one too.
service users {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "users.js"]
  env PEOPLE_URL = "http://{people}"

  platform lambda {
    timeout = 2s
    url public
  }
}

dependency people {
  specification "people.pbt"
}

random ids = "ada" or "bob"

action sign_up(person from ids) {
  do http POST "/signup" to users.public with body {"userId": person}
  expect http POST "/add" to people.api with body {"userId": person}
  expect response with status 200
}

action look_up(person from ids) {
  do http POST "/lookup" to users.public with body {"userId": person}
  expect http POST "/profile" to people.api with body {"userId": person}
  when person in people.persons -> expect response with status 200, body {"found": true}
  otherwise                     -> expect response with status 200, body {"found": false}
}
