// A referral programme of two Lambda functions and two services they use (SPEC.md): api answers users
// through a function URL; events records signups and pays rewards from an SQS queue; store holds the
// referrals and bank pays the rewards.
service api {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/var/task"
  workdir = "/var/task"
  command = ["./api"]
  env STORE_URL = "http://{store.api}"

  platform lambda {
    url public
  }
}

service events {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/var/task"
  workdir = "/var/task"
  command = ["./events"]
  env STORE_URL = "http://{store.api}"
  env BANK_URL = "http://{bank.api}"

  platform lambda {
    timeout = 2s

    event_source events {
      queue = sqs.events
      batch_size = 10
      report_batch_item_failures = true
    }
  }
}

service store {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./store", "--port", "{api}"]

  platform server {
    port api = 8080
  }
}

service bank {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./bank", "--port", "{api}"]

  platform server {
    port api = 8081
  }
}

// Other services send what happened to this queue; only the event source reads it.
dependency sqs {
  imitate sqs at "sqs.test:80"
  queue events
}

// The balance of each open account (bank), and each user's referral (store). The messages other services
// sent: the user and ref of each signup, the user of each filled order, and every message that is neither.
state balances = empty map
state referrals = empty map
state signups = empty map
state fills = empty map
state others = empty set

// Two users, so that referrals, orders and accounts meet; every bug needs no more. SPEC.md allows any of
// /[A-Za-z0-9_-]{1,32}/.
random users = text matching /[ab]/
random any_signup = {
  "type": "signed_up",
  "user": text matching /[A-Za-z0-9_-]{1,32}/,
  "ref": text matching /[A-Za-z0-9_-]{1,32}/ or null,
}
random not_json = text matching /[a-z ]{1,8}/

action open_account(user from users) {
  do http PUT "/accounts/{user}" to bank.api
  when user in balances -> {
    expect response with status 200, body {"user": user, "balance": balances[user]}
  }
  otherwise             -> {
    expect response with status 200, body {"user": user, "balance": 0}
    afterwards balances[user] becomes 0
  }
}

action get_account(user from users) {
  do http GET "/accounts/{user}" to bank.api
  when user in balances -> {
    expect response with status 200, body {"user": user, "balance": balances[user]}
  }
  otherwise             -> expect response with status 404, body {"error": "not_found"}
}

// A user reads their own referral through the function URL; the gateway in front of it names the user.
action get_referral(user from users, viewer from users) {
  do http GET "/referrals/{user}" to api.public with headers {"X-User": viewer}
  when viewer != user    -> expect response with status 403, body {"error": "forbidden"}
  when user in referrals -> expect response with status 200, body referrals[user]
  otherwise              -> expect response with status 404, body {"error": "not_found"}
}

action sign_up(user from users, ref from users or null) {
  do sqs send new m to sqs.events with body {"type": "signed_up", "user": user, "ref": ref}
  afterwards signups[m] becomes {"user": user, "ref": ref}
}

action fill_order(user from users) {
  do sqs send new m to sqs.events with body {"type": "order_filled", "user": user}
  afterwards fills[m] becomes user
}

action send_invalid(body from invalid any_signup) {
  do sqs send new m to sqs.events with body body
  afterwards m in others
}

action send_text(body from not_json) {
  do sqs send new m to sqs.events with body body
  afterwards m in others
}

// The event source delivers a signup: at least once, in any order, perhaps with others in one invocation.
// The first referral recorded for a user is theirs.
action signup(m from one of signups) {
  do sqs deliver m from sqs.events
  when signups[m]["ref"] == null or signups[m]["ref"] == signups[m]["user"] -> {
    expect response with deleted true
  }
  when signups[m]["user"] in referrals                                      -> {
    expect response with deleted true
  }
  otherwise                                                                 -> {
    expect response with deleted true
    afterwards referrals[signups[m]["user"]] becomes {
      "user": signups[m]["user"],
      "sharer": signups[m]["ref"],
      "reward": "awaiting_first_trade",
      "sharer_reward": "awaiting_first_trade",
    }
  }
}

// A filled order pays every reward of the user's referral that still awaits it, the user's own first. A
// reward the bank refuses, for an account that is not open, leaves the message to be delivered again.
action order_filled(m from one of fills) {
  do sqs deliver m from sqs.events
  when fills[m] not in referrals                                                                                 -> {
    expect response with deleted true
  }
  when referrals[fills[m]]["reward"] == "awaiting_first_trade" and fills[m] not in balances                      -> {
    expect response with deleted false
  }
  when referrals[fills[m]]["reward"] == "awaiting_first_trade" and referrals[fills[m]]["sharer"] not in balances -> {
    expect response with deleted false
    afterwards balances[fills[m]] becomes balances[fills[m]] + 100
    afterwards referrals[fills[m]] becomes {...referrals[fills[m]], "reward": "granted"}
  }
  when referrals[fills[m]]["reward"] == "awaiting_first_trade"                                                   -> {
    expect response with deleted true
    afterwards balances[fills[m]] becomes balances[fills[m]] + 100
    afterwards balances[referrals[fills[m]]["sharer"]] becomes balances[referrals[fills[m]]["sharer"]] + 50
    afterwards referrals[fills[m]] becomes {
      ...referrals[fills[m]],
      "reward": "granted",
      "sharer_reward": "granted",
    }
  }
  // The user's own reward is paid; the sharer's may not be.
  when referrals[fills[m]]["sharer_reward"] == "granted"                                                         -> {
    expect response with deleted true
  }
  when referrals[fills[m]]["sharer"] not in balances                                                             -> {
    expect response with deleted false
  }
  otherwise                                                                                                      -> {
    expect response with deleted true
    afterwards balances[referrals[fills[m]]["sharer"]] becomes balances[referrals[fills[m]]["sharer"]] + 50
    afterwards referrals[fills[m]] becomes {...referrals[fills[m]], "sharer_reward": "granted"}
  }
}

// Anything else is deleted and changes nothing.
action invalid_message(m from one of others) {
  do sqs deliver m from sqs.events
  expect response with deleted true
}
