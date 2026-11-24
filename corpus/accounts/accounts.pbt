// Bank accounts over HTTP with JSON bodies.
service accounts {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  ready_timeout = 10s

  platform server {
    port api = 8080
  }
}

// The open accounts and their balances, and every id the service has returned.
state balances = empty map
state issued = empty set

// All deposits minus all withdrawals; transfers move money but do not change it.
state net = 0

random ids = one of issued or integer between 1 and 1000
random amounts = earlier amounts or integer between 1 and 2000
random non_positive = integer between -1000 and 0

action open() {
  do http POST "/accounts" to accounts.api
  expect response with
    status 201,
    body {"id": any id where id > 0 and id not in issued, "balance": 0}
  afterwards balances[id] becomes 0
  afterwards id in issued
}

action get(id from ids) {
  do http GET "/accounts/{id}" to accounts.api
  when id in balances -> expect response with status 200, body {"id": id, "balance": balances[id]}
  otherwise           -> expect response with status 404, body {"error": "not_found"}
}

action deposit(id from ids, amount from amounts) {
  do http POST "/accounts/{id}/deposit" to accounts.api with body {"amount": amount}
  when id not in balances -> expect response with status 404, body {"error": "not_found"}
  otherwise               -> {
    expect response with status 200, body {"balance": balances[id] + amount}
    afterwards balances[id] becomes balances[id] + amount
    afterwards net becomes net + amount
  }
}

// Amounts are checked before the account, so the answer does not depend on it.
action deposit_nothing(id from ids, amount from non_positive) {
  do http POST "/accounts/{id}/deposit" to accounts.api with body {"amount": amount}
  expect response with status 400, body {"error": "invalid_amount"}
}

action withdraw(id from ids, amount from amounts) {
  do http POST "/accounts/{id}/withdraw" to accounts.api with body {"amount": amount}
  when id not in balances    -> expect response with status 404, body {"error": "not_found"}
  when amount > balances[id] -> {
    expect response with status 409, body {"error": "insufficient_funds"}
  }
  otherwise                  -> {
    expect response with status 200, body {"balance": balances[id] - amount}
    afterwards balances[id] becomes balances[id] - amount
    afterwards net becomes net - amount
  }
}

action transfer(source from ids, target from ids, amount from amounts) {
  do http POST "/transfers" to accounts.api with
    body {"from": source, "to": target, "amount": amount}
  when source not in balances    -> expect response with status 404, body {"error": "not_found"}
  when target not in balances    -> expect response with status 404, body {"error": "not_found"}
  when amount > balances[source] -> {
    expect response with status 409, body {"error": "insufficient_funds"}
  }
  // A transfer to the same account changes nothing.
  when source == target          -> {
    expect response with
      status 200,
      body {"from_balance": balances[source], "to_balance": balances[source]}
  }
  otherwise                      -> {
    expect response with
      status 200,
      body {"from_balance": balances[source] - amount, "to_balance": balances[target] + amount}
    afterwards balances[source] becomes balances[source] - amount
    afterwards balances[target] becomes balances[target] + amount
  }
}

action close(id from ids) {
  do http DELETE "/accounts/{id}" to accounts.api
  when id not in balances -> expect response with status 404, body {"error": "not_found"}
  when balances[id] != 0  -> expect response with status 409, body {"error": "balance_not_zero"}
  otherwise               -> {
    expect response with status 204
    afterwards id not in balances
  }
}

invariant no_negative_balance {
  all(balances[id] >= 0 for each id in balances)
}

invariant balances_add_up {
  sum(balances[id] for each id in balances) == net
}
