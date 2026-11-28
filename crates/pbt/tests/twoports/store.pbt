// A store of two functions over one state (ADR 0061): `admin` stocks items, and `api` says whether one is
// stocked. Each is reached at its own function URL. Only imitated here: its functions are not built.
service api {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  command = ["node", "store.js"]

  platform lambda {
    url public
  }
}

service admin {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  command = ["node", "store.js"]

  platform lambda {
    url public
  }
}

state stocked = empty set

random items = "nut" or "bolt"

action stock(item from items) {
  do http POST "/stock" to admin.public with body {"item": item}
  expect response with status 204
  afterwards item in stocked
}

action has(item from items) {
  do http POST "/has" to api.public with body {"item": item}
  expect response with status 200, body {"stocked": item in stocked}
}
