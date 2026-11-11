// A service that signs users up and in through Cognito's API with the AWS SDK, and trusts the ID tokens of
// one app client of the user pool, which it checks itself, as verifiers do: it fetches the pool's keys from
// the issuer. The SDK and the verifier reach Cognito at AWS's own address, served over TLS (ADR 0049). Each
// of its variants other than `correct` leaves out one check of a token.
service api {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "{api}"]
  env USER_POOL_ID = "eu-west-1_notices"
  env CLIENT_ID = "notices-app"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  ready_timeout = 20s

  platform server {
    port api = 8080
  }
}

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

// The users created; the user each ID token of the app was issued to; ID tokens of the other client; and
// tokens forged from the app's.
state users = empty set
state tokens = empty map
state foreign = empty set
state forged = empty set

random names = "ada" or "bob"
random presented = one of tokens or one of foreign or one of forged

action register(name from names) {
  do cognito create_user to cognito.users with
    username name,
    password "notices-1",
    attributes {"email": "{name}@example.com", "email_verified": "true"}
  when name in users -> expect response with created false
  otherwise          -> {
    expect response with created true
    afterwards name in users
  }
}

// The service creates the user through Cognito's API.
action sign_up(name from names) {
  do http POST "/signup" to api.api with body {"username": name, "password": "notices-1"}
  when name in users -> expect response with status 409, body {"error": "taken"}
  otherwise          -> {
    expect response with status 201, body {"username": name}
    expect cognito create_user to cognito.users with
      username name,
      attributes {"email": "{name}@example.com", "email_verified": "true"}
    afterwards name in users
  }
}

// The service signs the user in through Cognito's API, and answers the ID token.
action log_in(name from one of users) {
  do http POST "/login" to api.api with body {"username": name, "password": "notices-1"}
  expect response with status 200, body {"token": any token}
  afterwards tokens[token] becomes name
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

// The service takes the app's own tokens, and no other.
action me(token from presented) {
  do http GET "/me" to api.api with headers {"Authorization": "Bearer {token}"}
  when token in tokens -> expect response with status 200, body {"username": tokens[token]}
  otherwise            -> expect response with status 401, body {"error": "unauthorized"}
}
