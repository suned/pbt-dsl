// A people service, only imitated here (ADR 0061): it learns of each user from `UserCreated`, through its
// own rule on the shared bus and its own queue, and answers whether it knows someone. Its functions are not
// built.
service people_api {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  command = ["node", "people.js"]

  platform lambda {
    url public
  }
}

service people_events {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  command = ["node", "people.js"]

  platform lambda {
    event_source events {
      queue = sqs.people_events
      batch_size = 1
    }
  }
}

dependency sqs {
  imitate sqs at "sqs.test:80"

  queue people_events {
    name = "people-events"
  }
}

dependency eventbridge {
  imitate eventbridge at "events.test:80"

  bus shared {
    name = "bus"
  }

  rule users {
    bus = shared
    pattern = {"detail-type": ["UserCreated"]}
  }

  target people_queue {
    rule = users
    queue = sqs.people_events
  }
}

state persons = empty set

random ids = "ada" or "bob"

action create_person() {
  do sqs deliver from sqs.people_events with
    source "test.users",
    detail {"userId": any person, ...}
  expect response with deleted true
  afterwards person in persons
}

action profile(person from ids) {
  do http POST "/profile" to people_api.public with body {"userId": person}
  when person in persons -> expect response with status 200, body {"found": true}
  otherwise              -> expect response with status 404
}
