// Notices on topics (SPEC.md). Users sign in to a Cognito user pool, follow topics over a REST API and hear
// of notices on them over a WebSocket API; other services post notices through an SQS queue. api answers
// GraphQL queries and mutations behind the REST API's Cognito authorizer; socket speaks graphql-transport-ws
// behind the WebSocket API and checks tokens itself; publisher takes the notices from the queue and posts
// them to every subscriber who follows their topic. store holds follows and connections.
service api {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "runtime.js", "api.js"]
  env STORE_URL = "http://{store.api}"

  platform lambda {
    timeout = 3s
  }
}

service socket {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "runtime.js", "socket.js"]
  env STORE_URL = "http://{store.api}"
  env CONNECTIONS_URL = "http://{gateway.ws}"
  env USER_POOL_ID = "eu-west-1_notices"
  env CLIENT_ID = "notices-app"

  platform lambda {
    timeout = 3s
  }
}

service publisher {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "runtime.js", "publisher.js"]
  env STORE_URL = "http://{store.api}"
  env CONNECTIONS_URL = "http://{gateway.ws}"

  platform lambda {
    timeout = 3s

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

// Cognito, at AWS's own address: tokens' issuer is https://cognito-idp.eu-west-1.amazonaws.com/eu-west-1_notices,
// where socket fetches the keys. `admin` stands for another app of the same pool, whose tokens socket must
// not take.
dependency cognito {
  imitate cognito at "https://cognito-idp.eu-west-1.amazonaws.com"

  user_pool users {
    id = "eu-west-1_notices"
  }

  client app {
    pool = users
    id = "notices-app"
    auth_flows = ["user_password"]
  }

  client admin {
    pool = users
    id = "notices-admin"
    auth_flows = ["user_password"]
  }
}

// The app's two APIs, as its Terraform declares them.
dependency gateway {
  imitate api_gateway at "execute-api.test:80"
  rest_api graphql

  authorizer users {
    api = graphql
    type = "cognito_user_pools"
    user_pool = cognito.users
  }

  route root {
    api = graphql
    key = "ANY /"
    function = api
    authorizer = users
  }

  route proxy {
    api = graphql
    key = "ANY /\{proxy+\}"
    function = api
    authorizer = users
  }

  // Browsers ask before they post; the gateway answers, and the function never sees it.
  route preflight {
    api = graphql
    key = "OPTIONS /\{proxy+\}"
    mock_status = 204
    response_headers = {
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "GET,POST,OPTIONS",
      "Access-Control-Allow-Headers": "authorization,content-type",
    }
  }

  gateway_response cors_4xx {
    api = graphql
    type = "DEFAULT_4XX"
    headers = {"Access-Control-Allow-Origin": "*"}
  }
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

// Whether each user's email is verified; the user each ID token of the app was issued to; ID tokens of the
// other client; tokens forged from the app's; the user of each open subscription; every topic a user
// follows; and the notices other services sent.
state users = empty map
state tokens = empty map
state foreign = empty set
state forged = empty set
state listening = empty map
state follows = empty set
state queued = empty map

random names = "ada" or "bob"
random verification = "true" or "false"
random topics = "btc" or "eth"
random texts = text matching /[a-z ]{1,16}/
random not_json = text matching /[a-z ]{1,8}/

// Users are created by an administrator, with a password.
action register(name from names, verified from verification) {
  do cognito create_user to cognito.users with
    username name,
    password "notices-1",
    attributes {"email": "{name}@example.com", "email_verified": verified}
  when name in users -> expect response with created false
  otherwise          -> {
    expect response with created true
    afterwards users[name] becomes verified
  }
}

action sign_in(name from one of users) {
  do cognito sign_in to cognito.app with username name, password "notices-1"
  expect response with signed_in true, id_token any token
  afterwards tokens[token] becomes name
}

action sign_in_elsewhere(name from one of users) {
  do cognito sign_in to cognito.admin with username name, password "notices-1"
  expect response with signed_in true, id_token any token
  afterwards token in foreign
}

// A token of the app's, with one defect: the test case chooses which.
action forge(token from one of tokens) {
  do cognito forge from cognito.users with token token
  expect response with token any bad
  afterwards bad in forged
}

// Only a user whose email is verified may follow a topic.
action follow(token from one of tokens, topic from topics) {
  do graphql """mutation($topic: String!) { follow(topic: $topic) }""" to gateway.graphql with
    variables {"topic": topic},
    headers {"Authorization": token}
  when users[tokens[token]] == "false" -> {
    expect response with
      status 200,
      data {"follow": null},
      errors [{"path": ["follow"], "extensions": {"code": "FORBIDDEN"}, ...}]
  }
  otherwise                            -> {
    expect response with status 200, data {"follow": true}
    afterwards {"user": tokens[token], "topic": topic} in follows
  }
}

// The gateway refuses a forged token, with its CORS headers, and the function is not invoked.
action follow_forged(token from one of forged, topic from topics) {
  do http POST "/graphql" to gateway.graphql with
    headers {"Authorization": token},
    body {
      "query": """mutation($topic: String!) { follow(topic: $topic) }""",
      "variables": {"topic": topic},
    }
  expect response with
    status 401,
    headers {"Access-Control-Allow-Origin": "*", ...},
    body {"message": "Unauthorized"}
}

action send_invalid(token from one of tokens, body from not_json) {
  do http POST "/graphql" to gateway.graphql with headers {"Authorization": token}, body body
  expect response with status 400
}

action preflight() {
  do http OPTIONS "/graphql" to gateway.graphql
  expect response with
    status 204,
    headers {
      "Access-Control-Allow-Origin": "*",
      "Access-Control-Allow-Methods": "GET,POST,OPTIONS",
      "Access-Control-Allow-Headers": "authorization,content-type",
      ...
    }
}

// socket takes the app's own tokens, and no other.
action subscribe(token from one of tokens or one of foreign or one of forged) {
  do graphql """subscription { noticePosted { topic text } }""" to gateway.ws with
    init {"authorization": token}
  when token in tokens -> {
    expect response within 500ms with subscription new s
    afterwards listening[s] becomes tokens[token]
  }
  otherwise            -> expect response within 500ms with errors [{...}, ...]
}

// The client goes away without completing its subscription.
action leave(s from one of listening) {
  do graphql disconnect s
  afterwards s not in listening
}

action notice(topic from topics, body from texts) {
  do sqs send new m to sqs.notices with body {"topic": topic, "text": body}
  afterwards queued[m] becomes {"topic": topic, "text": body}
}

// Every subscriber who follows the notice's topic hears of it, as often as it is delivered.
action publish(m from one of queued) {
  do sqs deliver m from sqs.notices
  expect response within 3s with deleted true
  for each s in listening if {"user": listening[s], "topic": queued[m]["topic"]} in follows {
    expect event on s within 1s with data {"noticePosted": queued[m]}
  }
}
