// A shop that uses both functions of a store, each at its own address (ADR 0061, 0062).
service shop {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/var/task"
  workdir = "/var/task"
  command = ["node", "shop.js"]
  env STORE_API_URL = "http://{store.api.public}"
  env STORE_ADMIN_URL = "http://{store.admin.public}"

  platform lambda {
    timeout = 2s
    url public
  }
}

dependency store {
  specification "store.pbt"
}

random items = "nut" or "bolt"

action restock(item from items) {
  do http POST "/restock" to shop.public with body {"item": item}
  expect http POST "/stock" to store.admin.public with body {"item": item}
  expect response with status 200
}

action check(item from items) {
  do http POST "/check" to shop.public with body {"item": item}
  expect http POST "/has" to store.api.public with body {"item": item}
  when item in store.stocked -> expect response with status 200, body {"stocked": true}
  otherwise                  -> expect response with status 200, body {"stocked": false}
}
