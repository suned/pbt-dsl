// An in-memory key-value store over HTTP.
service kv_store {
  port api
}

state store = empty map

random keys = earlier keys or text matching /[A-Za-z0-9_-]{1,64}/
random values = text

action put(key from keys, value from values) {
  request http PUT "/kv/{key}" on api with body value
  when key in store -> expect status 200, body ""
  otherwise         -> expect status 201, body ""
  afterwards store[key] = value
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
