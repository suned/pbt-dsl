// Named canvases of pixels, over HTTP with JSON bodies.
service canvases {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--analytics", "http://analytics.test/capture"]
  port api = 8080
  ready_timeout = 10s
  // Python's 12 MiB once ready, 12 MiB for the canvases at full capacity, and 8 MiB for the rest,
  // including the page cache it needs.
  memory_limit = 32MiB
}

// The size and the colour of every canvas.
state width = empty map
state height = empty map
state colour = empty map

random names = earlier names or text matching /[a-z0-9]{1,8}(-[a-z0-9]{1,8}){0,2}/

// Names the service must refuse: a word and a character outside the rule.
random invalid_names = text matching /[a-z0-9]{1,40}[!._]/
random sides = integer between 1 and 2048
random coordinates = integer between 0 and 2047
random colours = text matching /#[0-9a-f]{6}/

// A PUT or fill that succeeds touches every pixel of a canvas. Everything else is quick.
action put(name from names, w from sides, h from sides) {
  request http PUT "/canvases/{name}" on api with body {"width": w, "height": h}
  // The canvases hold 4,194,304 pixels in all. A canvas being replaced still counts.
  when sum of width[n] * height[n] for each n in width + w * h > 4194304 -> {
    expect status 507, body {"error": "full"}, within 50ms
  }
  when name in width                                                     -> {
    expect status 200, body {"width": w, "height": h}, within 100ms
    afterwards width[name] becomes w
    afterwards height[name] becomes h
    afterwards colour[name] becomes "#ffffff"
  }
  // A new canvas is reported in the background, without making the response wait.
  otherwise                                                              -> {
    expect status 201, body {"width": w, "height": h}, within 100ms
    expect http POST "/capture" on "analytics.test:80" with body {
      "event": "canvas_created",
      "name": name,
    }, within 50ms
    afterwards width[name] becomes w
    afterwards height[name] becomes h
    afterwards colour[name] becomes "#ffffff"
  }
}

action put_invalid(name from invalid_names) {
  request http PUT "/canvases/{name}" on api with body {"width": 1, "height": 1}
  expect status 400, body {"error": "invalid_name"}, within 50ms
}

action fill(name from names, c from colours) {
  request http POST "/canvases/{name}/fill" on api with body {"colour": c}
  when name not in width -> expect status 404, body {"error": "not_found"}, within 50ms
  otherwise              -> {
    expect status 204, within 100ms
    afterwards colour[name] becomes c
  }
}

action get(name from names, x from coordinates, y from coordinates) {
  request http GET "/canvases/{name}/pixels/{x}/{y}" on api
  when name not in width                     -> expect status 404, body {"error": "not_found"},
    within 50ms
  when x >= width[name] or y >= height[name] -> expect status 404, body {"error": "not_found"},
    within 50ms
  otherwise                                  -> expect status 200, body {"colour": colour[name]},
    within 50ms
}

action delete(name from names) {
  request http DELETE "/canvases/{name}" on api
  when name not in width -> expect status 404, body {"error": "not_found"}, within 50ms
  otherwise              -> {
    expect status 204, within 50ms
    afterwards name not in width
    afterwards name not in height
    afterwards name not in colour
  }
}
