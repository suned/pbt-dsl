// Session tokens that expire, over HTTP with JSON bodies.
service sessions {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  ready_timeout = 10s

  platform server {
    port api = 8080
  }
}

// The expiry and the lifetime of every session that has not been deleted, and every token the
// service has returned.
state expiry = empty map
state lifetime = empty map
state issued = empty set

random ttls = duration between 1s and 24h
random delays = duration between 1s and 28h or earlier ttls
random tokens = one of issued or text matching /[A-Za-z0-9_-]{22}/

// Lifetimes the service must refuse, as they are sent: whole seconds.
random invalid_ttls = integer between -1000 and 0 or integer between 86401 and 100000

// Time passes between requests.
action timestep(delay from delays) {
  do clock advance delay
}

// No session lasts longer than its lifetime from now.
invariant within_lifetime {
  all(expiry[token] <= now + lifetime[token] for each token in expiry)
}

action create(ttl from ttls) {
  do http POST "/sessions" to sessions.api with body {"ttl": seconds(ttl)}
  expect response with
    status 201,
    body {"token": any token where token not in issued, "expires_at": unix_seconds(now + ttl)}
  afterwards expiry[token] becomes now + ttl
  afterwards lifetime[token] becomes ttl
  afterwards token in issued
}

action create_invalid(ttl from invalid_ttls) {
  do http POST "/sessions" to sessions.api with body {"ttl": ttl}
  expect response with status 400, body {"error": "invalid_ttl"}
}

// A session expires at its expiry time, not after it.
action get(token from tokens) {
  do http GET "/sessions/{token}" to sessions.api
  when token not in expiry  -> expect response with status 404, body {"error": "not_found"}
  when now >= expiry[token] -> expect response with status 401, body {"error": "expired"}
  otherwise                 -> {
    expect response with status 200, body {"expires_at": unix_seconds(expiry[token])}
  }
}

action refresh(token from tokens) {
  do http POST "/sessions/{token}/refresh" to sessions.api
  when token not in expiry  -> expect response with status 404, body {"error": "not_found"}
  when now >= expiry[token] -> expect response with status 401, body {"error": "expired"}
  otherwise                 -> {
    expect response with status 200, body {"expires_at": unix_seconds(now + lifetime[token])}
    afterwards expiry[token] becomes now + lifetime[token]
  }
}

action delete(token from tokens) {
  do http DELETE "/sessions/{token}" to sessions.api
  when token not in expiry -> expect response with status 404, body {"error": "not_found"}
  otherwise                -> {
    expect response with status 204
    afterwards token not in expiry
    afterwards token not in lifetime
  }
}
