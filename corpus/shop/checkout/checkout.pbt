// Checkout on its own (SPEC.md), with inventory and payments imitated from the specifications their own
// tests use (ADR 0031). Its calls to them are effects, under ADR 0021's closed world: every call it makes is
// a line below.
service checkout {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}", "--inventory", "http://{inventory.api}", "--payments", "http://{payments.api}"]

  platform server {
    port api = 8080
  }
}

dependency inventory {
  imitate "../inventory/inventory.pbt" at "inventory:8080"
}

dependency payments {
  imitate "../payments/payments.pbt" at "payments:8080"
}

// Every order placed, by id.
state orders = empty map

random quantities = integer between 1 and 3
random order_ids = one of orders or text matching /ord_[0-9]{1,3}/

// An operator stocks inventory and opens accounts, through their public requests; the imitations answer and
// keep what they are told.
action stock(sku from inventory.skus, quantity from inventory.levels, price from inventory.prices) {
  do http PUT "/stock/{sku}" to inventory.api with body {"quantity": quantity, "price": price}
  expect response with status 200
}

action open(account from payments.accounts, balance from payments.money) {
  do http PUT "/accounts/{account}" to payments.api with body {"balance": balance}
  expect response with status 200
}

// Checkout reads the current price, reserves the stock, and charges the amount at that price; a refused
// charge releases the reservation.
action place(account from payments.accounts, sku from inventory.skus, quantity from quantities) {
  do http POST "/orders" to checkout.api with
    body {"account": account, "sku": sku, "quantity": quantity}
  expect http GET "/stock/{sku}" to inventory.api answered with status any found
  when found == 404 -> expect response with status 404, body {"error": "unknown_sku"}
  otherwise         -> {
    expect http POST "/reservations" to inventory.api with
      body {"order": any id where id not in orders, "sku": sku, "quantity": quantity}
    answered with status 409
    expect response with status 409, body {"error": "out_of_stock"}
  } or {
    expect http POST "/reservations" to inventory.api with
      body {"order": any id where id not in orders, "sku": sku, "quantity": quantity}
    answered with status 201
    expect http POST "/charges" to payments.api with
      headers {"Idempotency-Key": id, ...},
      body {"order": id, "account": account, "amount": quantity * inventory.stock[sku]["price"]}
    answered with status 201
    expect response with
      status 201,
      body {
        "id": id,
        "account": account,
        "sku": sku,
        "quantity": quantity,
        "amount": quantity * inventory.stock[sku]["price"],
        "status": "placed",
      }
    afterwards orders[id] becomes {
      "id": id,
      "account": account,
      "sku": sku,
      "quantity": quantity,
      "amount": quantity * inventory.stock[sku]["price"],
      "status": "placed",
    }
  } or {
    expect http POST "/reservations" to inventory.api with
      body {"order": any id where id not in orders, "sku": sku, "quantity": quantity}
    answered with status 201
    expect http POST "/charges" to payments.api with
      headers {"Idempotency-Key": id, ...},
      body {"order": id, "account": account, "amount": quantity * inventory.stock[sku]["price"]}
    answered with status 404
    expect http DELETE "/reservations/{id}" to inventory.api
    expect response with status 404, body {"error": "unknown_account"}
  } or {
    expect http POST "/reservations" to inventory.api with
      body {"order": any id where id not in orders, "sku": sku, "quantity": quantity}
    answered with status 201
    expect http POST "/charges" to payments.api with
      headers {"Idempotency-Key": id, ...},
      body {"order": id, "account": account, "amount": quantity * inventory.stock[sku]["price"]}
    answered with status 402
    expect http DELETE "/reservations/{id}" to inventory.api
    expect response with status 402, body {"error": "insufficient_funds"}
  }
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" to checkout.api
  when id in orders -> expect response with status 200, body orders[id]
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

// Checkout releases the stock and refunds the charge every time, and relies on both being idempotent.
action cancel(id from order_ids) {
  do http POST "/orders/{id}/cancel" to checkout.api
  when id not in orders -> expect response with status 404, body {"error": "not_found"}
  otherwise             -> {
    expect http DELETE "/reservations/{id}" to inventory.api
    expect http POST "/refunds" to payments.api with body {"order": id} answered with status 200
    expect response with status 200, body {...orders[id], "status": "cancelled"}
    afterwards orders[id]["status"] becomes "cancelled"
  }
}
