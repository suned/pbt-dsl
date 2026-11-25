// A function fed by a queue of tasks, whose kind is the message's `taskName` attribute (ADR 0055). Other
// services send greetings to greet and tasks of other kinds; the function greets on the done queue, and
// keeps any other task.
service worker {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "function.js"]
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env DONE_QUEUE_URL = "http://{sqs}/000000000000/done"

  platform lambda {
    timeout = 2s

    event_source tasks {
      queue = sqs.tasks
      batch_size = 1
    }
  }
}

dependency sqs {
  imitate sqs at "sqs.test:80"
  queue tasks
  queue done
}

// The name each greeting is for, by its message; the tasks of other kinds.
state greetings = empty map
state others = empty set

random names = "ada" or "bob"
random kinds = "count" or "Greet"

action ask_greeting(name from names) {
  do sqs send new t to sqs.tasks with body {"name": name}, attributes {"taskName": "greet"}
  afterwards greetings[t] becomes name
}

action ask_other(name from names, kind from kinds) {
  do sqs send new t to sqs.tasks with body {"name": name}, attributes {"taskName": kind}
  afterwards t in others
}

action greet(t from one of greetings) {
  do sqs deliver t from sqs.tasks
  expect response with deleted true
  expect sqs send to sqs.done with
    body {"greeting": "hello {greetings[t]}"},
    attributes {"taskName": "greeted", "attempt": 1}
}

action other(t from one of others) {
  do sqs deliver t from sqs.tasks
  expect response with deleted false
}
