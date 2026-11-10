// Notices over a WebSocket API (ADR 0048): socket speaks graphql-transport-ws to each client behind
// `$connect`, `$disconnect` and `$default`, and publisher takes notices other services send to a queue and
// posts them to every subscriber through the Management API. store holds the subscriptions.
service socket {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "socket.js"]
  env STORE_URL = "http://{store.api}"
  env CONNECTIONS_URL = "http://{gateway.ws}"

  platform lambda {
    timeout = 2s
  }
}

service publisher {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "publisher.js"]
  env STORE_URL = "http://{store.api}"
  env CONNECTIONS_URL = "http://{gateway.ws}"

  platform lambda {
    timeout = 2s

    event_source notices {
      queue = sqs.notices
      batch_size = 1
    }
  }
}

service store {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "store.js", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

protocol graphql {
  schema = "schema.graphql"
  subscription_endpoint = "/"
}

dependency sqs {
  imitate sqs at "sqs.test:80"
  queue notices
}

dependency gateway {
  imitate api_gateway at "execute-api.test:80"
  websocket_api ws

  route connect {
    api = ws
    key = "$connect"
    function = socket
  }

  route disconnect {
    api = ws
    key = "$disconnect"
    function = socket
  }

  route messages {
    api = ws
    key = "$default"
    function = socket
  }
}

// Each open subscription, and the notices other services sent.
state listening = empty map
state queued = empty map

random texts = text matching /[a-z]{1,8}/

action subscribe() {
  do graphql """
    subscription { noticePosted { text } }
  """ to gateway.ws
  expect response within 300ms with subscription new s
  afterwards listening[s] becomes true
}

// The client goes away without completing its subscription.
action leave(s from one of listening) {
  do graphql disconnect s
  afterwards s not in listening
}

action notice(body from texts) {
  do sqs send new m to sqs.notices with body {"text": body}
  afterwards queued[m] becomes body
}

// Every subscriber hears of a notice, as often as it is delivered.
action publish(m from one of queued) {
  do sqs deliver m from sqs.notices
  expect response within 2s with deleted true
  for each s in listening {
    expect event on s within 1s with data {"noticePosted": {"text": queued[m]}}
  }
}
