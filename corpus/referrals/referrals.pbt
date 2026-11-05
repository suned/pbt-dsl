// A referral programme of two Lambda functions and two services they use (SPEC.md): api answers users
// through a function URL; store holds the referrals and bank pays the rewards. The events function, which
// records referrals from an SQS queue, joins when event sources do (ADR 0043).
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

// The balance of each open account (bank), and each user's referral (store).
state balances = empty map
state referrals = empty map

// Few users, so that referrals and accounts meet. SPEC.md allows any of /[A-Za-z0-9_-]{1,32}/.
random users = text matching /[a-c]/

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
