// An in-memory key-value store over HTTP.
service kv_store {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}

state store = empty map

random keys = earlier keys or text matching /[A-Za-z0-9_-]{1,64}/
random values = text

action put(key from keys, value from values) {
  request http PUT "/kv/{key}" on api with body value
  when key in store -> expect status 200, body ""
  otherwise         -> expect status 201, body ""
  afterwards store[key] becomes value
}

action get(key from keys) {
  request http GET "/kv/{key}" on api
  when key in store -> expect status 200, body store[key]
  otherwise         -> expect status 404
}

action delete(key from keys) {
  request http DELETE "/kv/{key}" on api
  when key in store -> expect status 204, body ""
  otherwise         -> expect status 404
  afterwards key not in store
}

invariant size {
  request http GET "/size" on api
  expect status 200, body "{count(store)}"
}
