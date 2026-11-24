// The part of a payment provider's API that deposits uses, and its contract, as SPEC.md states it. It is
// only imitated (ADR 0031): there is no image to run.
service provider {
  // Where webhooks are sent, and the key that signs them.
  setting webhook_url
  setting secret

  platform server {
    port api = 80
  }
}

// Every intent created, as it was answered; the answer to each idempotency key applied; the keys declined;
// and every event emitted, as it is sent.
state intents = empty map
state replies = empty map
state declined = empty set
state events = empty map

random keys = text matching /[ -~]{1,255}/
random amounts = integer between 1 and 99999999
random deposits = text with length between 1 and 500
random intent_ids = text matching /pi_[A-Za-z0-9]{1,24}/
random event_ids = text matching /evt_[A-Za-z0-9]{1,24}/

action create_intent(key from keys, amount from amounts, deposit from deposits) {
  do http POST "/v1/payment_intents" to provider.api with
    headers {"Idempotency-Key": key},
    body {"amount": amount, "currency": "dkk", "metadata": {"deposit": deposit}}
  // A key already applied gets the first answer again, and creates nothing.
  when key in declined -> {
    expect response with status 402, body {"error": {"type": "card_error", "code": "card_declined"}}
  }
  when key in replies  -> expect response with status 200, body intents[replies[key]]
  // Accepted: the intent is reported processing at once, and later succeeds or fails, which the provider
  // decides now. Or declined.
  otherwise            -> {
    expect response with
      status 200,
      body {
        "id": any id where id in intent_ids and id not in intents,
        "amount": amount,
        "currency": "dkk",
        "status": "processing",
        "metadata": {"deposit": deposit},
      }
    afterwards intents[id] becomes {
      "id": id,
      "amount": amount,
      "currency": "dkk",
      "status": "processing",
      "metadata": {"deposit": deposit},
    }
    afterwards replies[key] becomes id
    afterwards events[any p where p in event_ids and p not in events] becomes {
      "id": p,
      "type": "payment_intent.processing",
      "data": {
        "object": {
          "id": id,
          "amount": amount,
          "currency": "dkk",
          "status": "processing",
          "metadata": {"deposit": deposit},
        },
      },
    }
    {
      afterwards events[any f where f in event_ids and f not in events and f != p] becomes {
        "id": f,
        "type": "payment_intent.succeeded",
        "data": {
          "object": {
            "id": id,
            "amount": amount,
            "currency": "dkk",
            "status": "succeeded",
            "metadata": {"deposit": deposit},
          },
        },
      }
    } or {
      afterwards events[any f where f in event_ids and f not in events and f != p] becomes {
        "id": f,
        "type": "payment_intent.payment_failed",
        "data": {
          "object": {
            "id": id,
            "amount": amount,
            "currency": "dkk",
            "status": "requires_payment_method",
            "metadata": {"deposit": deposit},
          },
        },
      }
    }
    // Each event is sent to the webhook later, perhaps more than once, in any order, signed with the
    // secret (ADR 0052).
    for each e in [p, f] {
      eventually expect http POST "{webhook_url}" with
        headers {
          "Content-Type": "application/json",
          "Provider-Signature": "t={unix_seconds(now)},v1={hmac_sha256(secret, "{unix_seconds(now)}.{json(events[e])}")}",
        },
        body json(events[e])
    }
  } or {
    expect response with status 402, body {"error": {"type": "card_error", "code": "card_declined"}}
    afterwards key in declined
  }
}
