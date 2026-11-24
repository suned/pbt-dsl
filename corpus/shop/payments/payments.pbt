// Payments on its own (SPEC.md): what an operator and checkout send it. Checkout always charges with the
// order as the idempotency key, so this specification does too, and an order has at most one charge.
// Checkout's specification imitates it from this one (ADR 0031).
service payments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

// The balance of each account, the answer to each charge applied, by its key, each charge made, by order,
// and the orders refunded.
state balances = empty map
state applied = empty map
state charges = empty map
state refunded = empty set

// Few accounts and small numbers, so that amounts meet balances. SPEC.md allows larger ones.
random accounts = text matching /[a-b]/
random money = integer between 0 and 10
random amounts = integer between 1 and 10
random orders = one of charges or text matching /ord_[0-9]{1,3}/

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

// A charge whose amount equals the balance succeeds. A key already answered gets that answer again.
action charge(order from orders, account from accounts, amount from amounts) {
  do http POST "/charges" to payments.api with
    headers {"Idempotency-Key": order},
    body {"order": order, "account": account, "amount": amount}
  when order in applied           -> {
    expect response with status applied[order]["status"], body applied[order]["body"]
  }
  when account not in balances    -> {
    expect response with status 404, body {"error": "unknown_account"}
    afterwards applied[order] becomes {"status": 404, "body": {"error": "unknown_account"}}
  }
  when amount > balances[account] -> {
    expect response with status 402, body {"error": "insufficient_funds"}
    afterwards applied[order] becomes {"status": 402, "body": {"error": "insufficient_funds"}}
  }
  otherwise                       -> {
    expect response with status 201, body {"order": order, "account": account, "amount": amount}
    afterwards balances[account] becomes balances[account] - amount
    afterwards charges[order] becomes {"account": account, "amount": amount}
    afterwards applied[order] becomes {
      "status": 201,
      "body": {"order": order, "account": account, "amount": amount},
    }
  }
}

// Refunding is idempotent: a charge is refunded at most once.
action refund(order from orders) {
  do http POST "/refunds" to payments.api with body {"order": order}
  let charge = charges[order]
  let account = charge["account"]
  when order not in charges -> expect response with status 404, body {"error": "not_found"}
  when order in refunded    -> {
    expect response with status 200, body {"order": order, "amount": charge["amount"]}
  }
  otherwise                 -> {
    expect response with status 200, body {"order": order, "amount": charge["amount"]}
    afterwards balances[account] becomes balances[account] + charge["amount"]
    afterwards order in refunded
  }
}
