// A users service that puts `UserCreated` for each signup and looks people up in a people service, which is
// imitated from its own specification, consumer and all (ADR 0061): it learns of each user from the same
// events, when the test case delivers them.
service users {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "users.js"]
  env AWS_ENDPOINT_URL_EVENTBRIDGE = "http://{eventbridge}"
  env PEOPLE_URL = "http://{people.public}"

  platform lambda {
    timeout = 2s
    url public
  }
}

dependency eventbridge {
  imitate eventbridge at "events.test:80"

  bus shared {
    name = "bus"
  }
}

dependency people {
  specification "people.pbt"
}

random ids = "ada" or "bob"

action sign_up(person from ids) {
  do http POST "/signup" to users.public with body {"userId": person}
  expect response with status 200
  expect eventbridge put to eventbridge.shared with source "test.users", detail_type "UserCreated"
}

action look_up(person from ids) {
  do http POST "/lookup" to users.public with body {"userId": person}
  expect http POST "/profile" to people.public with body {"userId": person}
  when person in people.persons -> expect response with status 200, body {"found": true}
  otherwise                     -> expect response with status 200, body {"found": false}
}
