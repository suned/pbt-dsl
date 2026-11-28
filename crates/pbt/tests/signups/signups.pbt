// A consumer that takes what another service puts, by what it says (ADR 0062): `users` puts `UserCreated`
// on the bus for each signup, a rule sends it to `people`'s queue, and `people` announces each person on
// the done queue. `create_person` reads the person from the event, so the specification keeps no state of
// who signed up.
service users {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "function.js"]
  env ROLE = "users"
  env AWS_ENDPOINT_URL_EVENTBRIDGE = "http://{eventbridge}"

  platform lambda {
    timeout = 2s
    url public
  }
}

service people {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "function.js"]
  env ROLE = "people"
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env DONE_QUEUE_URL = "http://{sqs}/000000000000/done"

  platform lambda {
    timeout = 2s

    event_source events {
      queue = sqs.people_events
      batch_size = 1
    }
  }
}

dependency sqs {
  imitate sqs at "sqs.test:80"
  queue people_events
  queue done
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

// Each person created.
state persons = empty set

random people_ids = "ada" or "bob"

// What `users` puts is not stated here beyond its source and type, so that a consumer is what finds a
// field missing: a field left out is not checked.
action sign_up(person from people_ids) {
  do http POST "/" to users.public with body {"userId": person}
  expect response with status 200
  expect eventbridge put to eventbridge.shared with
    source "test.users",
    detail_type "UserCreated"
}

action create_person() {
  do sqs deliver from sqs.people_events with
    source "test.users",
    detail {"userId": any person where person != "", ...}
  expect response with deleted true
  expect sqs send to sqs.done with body {"created": person}
  afterwards person in persons
}
