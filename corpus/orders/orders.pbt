// Orders as nested JSON documents.
service orders {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}

// Every order the service accepted, by id: the order as it was sent, with its id, status and total.
state placed = empty map

random skus = text matching /[A-Z]{3}-[0-9]{3}/
random items = {
  "sku": skus,
  "quantity": integer between 1 and 99,
  "unit_price": integer between 0 and 100000,
}
random addresses = {
  "line": text with length between 1 and 100,
  "country": "DK" or "DE" or "NO" or "SE",
}

// What every order has, whatever its shipping.
random basics = {
  "customer": {
    "name": text with length between 1 and 50,
    "email": text matching /[^@ \t\r\n]{1,64}@[^@ \t\r\n]{1,35}/,
  },
  "items": list of items unique by "sku" with length between 1 and 10,
  "note": absent or text with length between 0 and 200,
}

// An address is required for delivery, and not allowed for pickup.
random orders = {...basics, "shipping": "pickup"}
  or {...basics, "shipping": "standard" or "express", "address": addresses}

random ids = one of placed or integer between 1 and 1000

// No request fails with a server error.
expect status any code where code < 500

action create(order from orders or invalid orders) {
  request http POST "/orders" on api with body order
  when order not in orders -> expect status 400, body {"error": "invalid_request"}
  otherwise                -> {
    expect status 201, body {"id": any id, "status": "open", "total": any total}
      where id not in placed
        and total = sum of item["quantity"] * item["unit_price"] for each item in order["items"]
    afterwards placed[id] becomes {...order, "id": id, "status": "open", "total": total}
  }
}

action get(id from ids) {
  request http GET "/orders/{id}" on api
  when id in placed -> expect status 200, body placed[id]
  otherwise         -> expect status 404, body {"error": "not_found"}
}

action cancel(id from ids) {
  request http POST "/orders/{id}/cancel" on api
  when id not in placed                   -> expect status 404, body {"error": "not_found"}
  when placed[id]["status"] = "cancelled" -> expect status 409, body {"error": "already_cancelled"}
  otherwise                               -> {
    expect status 200, body {"id": id, "status": "cancelled"}
    afterwards placed[id]["status"] becomes "cancelled"
  }
}

action list() {
  request http GET "/orders" on api
  expect status 200, body {
    "orders": [
      {"id": id, "status": placed[id]["status"], "total": placed[id]["total"]} for each id in placed
    ],
  }
}
