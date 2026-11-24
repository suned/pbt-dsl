// A shop of three services that call each other over HTTP (SPEC.md): checkout takes orders, and for each one
// reserves stock with inventory and charges the customer with payments.
service checkout {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "checkout" at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}", "--inventory", "http://{inventory.api}", "--payments", "http://{payments.api}"]

  platform server {
    port api = 8080
  }
}

service inventory {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "inventory" at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

service payments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "payments" at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

// The units available and the price of each SKU (inventory), the balance of each account (payments), and
// every order placed (checkout).
state stock = empty map
state balances = empty map
state orders = empty map

// Few SKUs and accounts and small numbers, so that orders name SKUs with stock and accounts with money, and
// amounts meet balances. SPEC.md allows larger ones.
random skus = text matching /[A-B]/
random accounts = text matching /[a-b]/
random levels = integer between 0 and 3
random prices = integer between 1 and 3
random money = integer between 0 and 10
random quantities = integer between 1 and 3
random order_ids = one of orders or text matching /ord_[0-9]{1,3}/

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

action set_balance(account from accounts, balance from money) {
  do http PUT "/accounts/{account}" to payments.api with body {"balance": balance}
  expect response with status 200, body {"account": account, "balance": balance}
  afterwards balances[account] becomes balance
}

action get_balance(account from accounts) {
  do http GET "/accounts/{account}" to payments.api
  when account in balances -> {
    expect response with status 200, body {"account": account, "balance": balances[account]}
  }
  otherwise                -> expect response with status 404, body {"error": "not_found"}
}

// An order that is refused leaves every service as it was. One that is placed has taken its units from
// inventory and its amount, at the price of the moment, from the account.
action place(account from accounts, sku from skus, quantity from quantities) {
  do http POST "/orders" to checkout.api with
    body {"account": account, "sku": sku, "quantity": quantity}
  when sku not in stock                                   -> {
    expect response with status 404, body {"error": "unknown_sku"}
  }
  when quantity > stock[sku]["available"]                 -> {
    expect response with status 409, body {"error": "out_of_stock"}
  }
  when account not in balances                            -> {
    expect response with status 404, body {"error": "unknown_account"}
  }
  when quantity * stock[sku]["price"] > balances[account] -> {
    expect response with status 402, body {"error": "insufficient_funds"}
  }
  otherwise                                               -> {
    expect response with
      status 201,
      body {
        "id": any id where id not in orders,
        "account": account,
        "sku": sku,
        "quantity": quantity,
        "amount": quantity * stock[sku]["price"],
        "status": "placed",
      }
    afterwards orders[id] becomes {
      "id": id,
      "account": account,
      "sku": sku,
      "quantity": quantity,
      "amount": quantity * stock[sku]["price"],
      "status": "placed",
    }
    afterwards stock[sku]["available"] becomes stock[sku]["available"] - quantity
    afterwards balances[account] becomes balances[account] - quantity * stock[sku]["price"]
  }
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" to checkout.api
  when id in orders -> expect response with status 200, body orders[id]
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

// Checkout releases the stock and refunds the charge every time, and relies on both being idempotent: a
// second cancellation changes nothing.
action cancel(id from order_ids) {
  do http POST "/orders/{id}/cancel" to checkout.api
  when id not in orders                    -> {
    expect response with status 404, body {"error": "not_found"}
  }
  when orders[id]["status"] == "cancelled" -> expect response with status 200, body orders[id]
  otherwise                                -> {
    expect response with
      status 200,
      body {
        "id": id,
        "account": orders[id]["account"],
        "sku": orders[id]["sku"],
        "quantity": orders[id]["quantity"],
        "amount": orders[id]["amount"],
        "status": "cancelled",
      }
    afterwards orders[id]["status"] becomes "cancelled"
    afterwards stock[orders[id]["sku"]]["available"] becomes stock[orders[id]["sku"]]["available"] + orders[id]["quantity"]
    afterwards balances[orders[id]["account"]] becomes balances[orders[id]["account"]] + orders[id]["amount"]
  }
}
