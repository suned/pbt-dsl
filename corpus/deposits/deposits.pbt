// Deposits paid through a payment provider, with analytics on the side, which the framework answers `204`
// (ADR 0021). The provider is imitated from the part of its API this service uses (ADR 0031).
service deposits {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--provider", "http://{provider}", "--provider-secret", "whsec_test", "--analytics", "http://analytics.test"]
  ready_timeout = 10s

  platform server {
    port api = 8080
  }
}

dependency provider {
  imitate "provider.pbt" at "provider.test:80"
  webhook_url = "http://{deposits.api}/webhooks/provider"
  secret = "whsec_test"
}

// Every deposit by id, and the sum of those that succeeded.
state deposits = empty map
state total = 0

random amounts = integer between 1 and 1000000
random bodies = {"amount": amounts}
random ids = one of deposits or text matching /[a-z0-9_]{1,16}/
random signatures = text matching /t=[0-9]{10},v1=[0-9a-f]{64}/
random forged_events = {
  "id": provider.event_ids,
  "type": "payment_intent.succeeded" or "payment_intent.payment_failed" or "payment_intent.processing",
  "data": {"object": {"metadata": {"deposit": ids}}},
}

// The provider holds at most one intent for each deposit: a retry never charges twice.
invariant one_intent_per_deposit {
  all(
    all(
      i == j or provider.intents[i]["metadata"] != provider.intents[j]["metadata"]
      for each j in provider.intents
    )
    for each i in provider.intents
  )
}

action create(amount from amounts) {
  do http POST "/deposits" to deposits.api with body {"amount": amount}
  // The deposit's id is the idempotency key and the metadata. A failed call is made once more, with the
  // same key, and is the same call; `answer` is what the last attempt got.
  expect http POST "/v1/payment_intents" to provider.api with
    headers {"Idempotency-Key": any id where id not in deposits, ...},
    body {"amount": amount, "currency": "dkk", "metadata": {"deposit": id}}
  answered with status any answer
  when answer == 402          -> {
    expect response with status 201, body {"id": id, "amount": amount, "status": "failed"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "failed"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "failed"}
  }
  // The provider created the intent, whether or not deposits got its answer, which only faults lose.
  when id in provider.replies -> {
    expect response with
      status any status where status == 201 and answer == 200 or status == 202 and answer == null,
      body {"id": id, "amount": amount, "status": "pending"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "pending"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
    // The provider reports on the intent later, perhaps more than once: the first final report settles
    // the deposit, and any other report changes nothing (ADR 0052).
    eventually expect http POST "/webhooks/provider" to deposits.api from provider with
      body {"type": any type, "data": {"object": {"metadata": {"deposit": id}, ...}}, ...}
    -> {
      when deposits[id]["status"] != "pending"     -> expect response with status 204
      when type == "payment_intent.succeeded"      -> {
        expect response with status 204
        expect http POST "/capture" to "analytics.test:80" with
          body {"event": "deposit_succeeded", "properties": {"amount": amount}}
        afterwards deposits[id]["status"] becomes "succeeded"
        afterwards total becomes total + amount
      }
      when type == "payment_intent.payment_failed" -> {
        expect response with status 204
        afterwards deposits[id]["status"] becomes "failed"
      }
      otherwise                                    -> expect response with status 204
    }
  }
  // Both attempts failed, which only faults cause, and the provider created nothing.
  otherwise                   -> {
    expect response with status 202, body {"id": id, "amount": amount, "status": "pending"}
    expect http POST "/capture" to "analytics.test:80" with
      body {"event": "deposit_created", "properties": {"amount": amount, "status": "pending"}}
    afterwards deposits[id] becomes {"amount": amount, "status": "pending"}
  }
}

action create_invalid(body from invalid bodies) {
  do http POST "/deposits" to deposits.api with body body
  expect response with status 400, body {"error": "invalid_amount"}
}

// A webhook not signed with the secret is refused, whatever it says. A drawn signature is the right one
// with a probability of 2^-256.
action forged(event from forged_events, signature from signatures) {
  do http POST "/webhooks/provider" to deposits.api with
    headers {"Provider-Signature": signature},
    body event
  expect response with status 400, body {"error": "invalid_signature"}
}

action get(id from ids) {
  do http GET "/deposits/{id}" to deposits.api
  when id in deposits -> expect response with status 200, body {...deposits[id], "id": id}
  otherwise           -> expect response with status 404, body {"error": "not_found"}
}

action balance() {
  do http GET "/balance" to deposits.api
  expect response with status 200, body {"balance": total}
}
