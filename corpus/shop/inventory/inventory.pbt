// Inventory on its own (SPEC.md): what an operator and checkout send it. Checkout's specification imitates it
// from this one (ADR 0031).
service inventory {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

// The units available and the price of each SKU, every reservation made, by order, and the orders whose
// reservation is still held.
state stock = empty map
state reservations = empty map
state held = empty set

// Few SKUs and small numbers, so that reservations meet the stock. SPEC.md allows larger ones.
random skus = text matching /[A-B]/
random levels = integer between 0 and 3
random prices = integer between 1 and 3
random quantities = integer between 1 and 3
random orders = one of reservations or text matching /ord_[0-9]{1,3}/

action set_stock(sku from skus, quantity from levels, price from prices) {
  do http PUT "/stock/{sku}" to inventory.api with body {"quantity": quantity, "price": price}
  expect response with status 200, body {"sku": sku, "available": quantity, "price": price}
  afterwards stock[sku] becomes {"available": quantity, "price": price}
}

action get_stock(sku from skus) {
  do http GET "/stock/{sku}" to inventory.api
  when sku in stock -> {
    expect response with
      status 200,
      body {"sku": sku, "available": stock[sku]["available"], "price": stock[sku]["price"]}
  }
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

// A second reservation for an order gets the first's answer, and takes nothing.
action reserve(order from orders, sku from skus, quantity from quantities) {
  do http POST "/reservations" to inventory.api with
    body {"order": order, "sku": sku, "quantity": quantity}
  when order in reservations              -> {
    expect response with
      status 201,
      body {
        "order": order,
        "sku": reservations[order]["sku"],
        "quantity": reservations[order]["quantity"],
      }
  }
  when sku not in stock                   -> {
    expect response with status 404, body {"error": "not_found"}
  }
  when quantity > stock[sku]["available"] -> {
    expect response with status 409, body {"error": "out_of_stock"}
  }
  otherwise                               -> {
    expect response with status 201, body {"order": order, "sku": sku, "quantity": quantity}
    afterwards stock[sku]["available"] becomes stock[sku]["available"] - quantity
    afterwards reservations[order] becomes {"sku": sku, "quantity": quantity}
    afterwards order in held
  }
}

// Releasing returns a held reservation's units; releasing again changes nothing.
action release(order from orders) {
  do http DELETE "/reservations/{order}" to inventory.api
  let reservation = reservations[order]
  let sku = reservation["sku"]
  when order in held -> {
    expect response with status 204
    afterwards stock[sku]["available"] becomes stock[sku]["available"] + reservation["quantity"]
    afterwards order not in held
  }
  otherwise          -> expect response with status 204
}
