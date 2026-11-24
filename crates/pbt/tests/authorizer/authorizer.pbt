// A function behind an API Gateway REST API with a Cognito authorizer, and an HTTP API with a JWT authorizer
// (ADR 0048): the gateway checks each token against the user pool, refuses those the pool would not accept,
// and passes the claims of the others on to the function, each as text.
service follows {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "function.js"]

  platform lambda {
    timeout = 2s
  }
}

dependency cognito {
  imitate cognito at "cognito.test:80"

  user_pool users {
    id = "eu-west-1_notices"
  }

  client app {
    pool = users
    id = "notices-app"
    auth_flows = ["user_password"]
  }
}

dependency gateway {
  imitate api_gateway at "execute-api.test:80"
  rest_api public

  authorizer users {
    api = public
    type = "cognito_user_pools"
    user_pool = cognito.users
  }

  route proxy {
    api = public
    key = "ANY /\{proxy+\}"
    function = follows
    authorizer = users
  }

  gateway_response cors {
    api = public
    type = "DEFAULT_4XX"
    headers = {"Access-Control-Allow-Origin": "*"}
  }

  http_api http

  authorizer bearers {
    api = http
    type = "jwt"
    user_pool = cognito.users
  }

  route follow {
    api = http
    key = "POST /follow"
    function = follows
    authorizer = bearers
  }
}

// Whether each user's email is verified; the user each ID token was issued to; and tokens forged from them.
state users = empty map
state tokens = empty map
state forged = empty set

random names = "ada" or "bob"
random verification = "true" or "false"
random topics = "btc" or "eth"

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

// A token with one defect: the test case chooses which.
action forge(token from one of tokens) {
  do cognito forge from cognito.users with token token
  expect response with token any bad
  afterwards bad in forged
}

// Only a user whose email is verified may follow a topic.
action follow(token from one of tokens, topic from topics) {
  do http POST "/follow" to gateway.public with headers {"Authorization": token}, body {"topic": topic}
  when users[tokens[token]] == "false" -> expect response with status 403, body {"error": "forbidden"}
  otherwise                           -> {
    expect response with status 200, body {"follow": topic, "user": tokens[token]}
  }
}

// The gateway refuses a forged token, with its CORS headers, and the function is not invoked.
action follow_forged(token from one of forged, topic from topics) {
  do http POST "/follow" to gateway.public with headers {"Authorization": token}, body {"topic": topic}
  expect response with
    status 401,
    headers {"Access-Control-Allow-Origin": "*", ...},
    body {"message": "Unauthorized"}
}

action follow_anonymously(topic from topics) {
  do http POST "/follow" to gateway.public with body {"topic": topic}
  expect response with status 401, body {"message": "Unauthorized"}
}

// The HTTP API takes the token after `Bearer `.
action follow_over_http(token from one of tokens, topic from topics) {
  do http POST "/follow" to gateway.http with headers {"Authorization": "Bearer {token}"}, body {"topic": topic}
  when users[tokens[token]] == "false" -> expect response with status 403, body {"error": "forbidden"}
  otherwise                           -> {
    expect response with status 200, body {"follow": topic, "user": tokens[token]}
  }
}

action follow_forged_over_http(token from one of forged, topic from topics) {
  do http POST "/follow" to gateway.http with headers {"Authorization": "Bearer {token}"}, body {"topic": topic}
  expect response with status 401, body {"message": "Unauthorized"}
}

// An HTTP API answers a path no route takes with 404.
action unrouted(topic from topics) {
  do http POST "/unfollow" to gateway.http with body {"topic": topic}
  expect response with status 404, body {"message": "Not Found"}
}
