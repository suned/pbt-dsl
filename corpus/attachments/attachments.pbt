// Named blobs on disk, with a webhook told about every change.
service attachments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--webhook", "http://hooks.test/events"]
  ready_timeout = 10s

  platform server {
    port api = 8080
  }
}

// The value of every stored key, and the name of the file in /data that holds it.
state store = empty map
state files = empty map

random keys = earlier keys or text matching /[ -~]{1,64}/

// Keys the service must refuse.
random long_keys = text matching /[A-Za-z0-9]{65,80}/
random values = earlier values or text

// Each value is a file of its own, directly in /data, holding exactly the value, within 100 ms of the
// request. Every change is notified before the response.
action put(key from keys, value from values) {
  do http PUT "/attachments/{key}" to attachments.api with body value
  when key not in store    -> {
    expect response with status 201, body ""
    expect file created at "/data/{any name}" within 100ms with contents value
    expect http POST "/events" to "hooks.test:80" with body {"event": "created", "key": key}
    afterwards files[key] becomes name
  }
  when store[key] == value -> expect response with status 200, body ""
  otherwise                -> {
    expect response with status 200, body ""
    expect file changed at "/data/{files[key]}" within 100ms with contents value
    expect http POST "/events" to "hooks.test:80" with body {"event": "replaced", "key": key}
  }
  afterwards store[key] becomes value
}

action put_long(key from long_keys) {
  do http PUT "/attachments/{key}" to attachments.api with body ""
  expect response with status 400, body ""
}

// Reading changes nothing.
action get(key from keys) {
  do http GET "/attachments/{key}" to attachments.api
  when key in store -> expect response with status 200, body store[key]
  otherwise         -> expect response with status 404, body ""
}

action delete(key from keys) {
  do http DELETE "/attachments/{key}" to attachments.api
  when key in store -> {
    expect response with status 204, body ""
    expect file deleted at "/data/{files[key]}" within 100ms
    expect http POST "/events" to "hooks.test:80" with body {"event": "deleted", "key": key}
  }
  otherwise         -> expect response with status 404, body ""
  afterwards key not in store
  afterwards key not in files
}
