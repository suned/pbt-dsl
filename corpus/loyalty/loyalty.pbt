// A shop's orders and its loyalty programme, which talk through an EventBridge bus (SPEC.md). orders
// dispatches parcels and publishes what happens to an order; the carrier publishes each parcel it
// delivers, which a rule routes to orders' inbox queue; another rule invokes loyalty with every large
// order delivered or refunded, and loyalty records points in ledger.
service orders {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./orders", "--port", "{api}"]
  env AWS_ENDPOINT_URL_EVENTBRIDGE = "http://{eventbridge}"
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  env EVENT_BUS_NAME = "shop"
  env INBOX_QUEUE_URL = "http://{sqs}/000000000000/orders-inbox"

  platform server {
    port api = 8080
  }
}

service loyalty {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/var/task"
  workdir = "/var/task"
  command = ["./loyalty"]
  env LEDGER_URL = "http://{ledger.api}"

  platform lambda {
    timeout = 2s
    maximum_retry_attempts = 2
    maximum_event_age = 6h
    on_failure = sqs.loyalty_failed
  }
}

service ledger {
  image = "public.ecr.aws/lambda/provided:al2023"
  layer "bin" at "/sut"
  workdir = "/sut"
  command = ["./ledger", "--port", "{api}"]

  platform server {
    port api = 8081
  }
}

// The shop's bus, as its Terraform declares it: the carrier's deliveries go to orders' inbox, and orders'
// outcomes for large orders invoke loyalty.
dependency eventbridge {
  imitate eventbridge at "events.test:80"
  bus shop

  rule parcels {
    bus = shop
    pattern = {"source": [{"prefix": "carrier."}], "detail-type": ["ParcelDelivered"]}
  }

  target inbox {
    rule = parcels
    queue = sqs.inbox
    input_paths = {"order": "$.detail.order", "parcel": "$.detail.parcel"}
    input_template = """{"order": <order>, "parcel": <parcel>}"""
  }

  rule outcomes {
    bus = shop
    pattern = {
      "source": ["shop.orders"],
      "detail-type": ["OrderDelivered", "OrderRefunded"],
      "detail": {"total": [{"numeric": [">=", 100]}]},
    }
  }

  target loyalty {
    rule = outcomes
    function = loyalty
  }
}

dependency sqs {
  imitate sqs at "sqs.test:80"

  queue inbox {
    name = "orders-inbox"
  }
  queue loyalty_failed
}

// Every order, and each parcel dispatched, which the carrier may deliver; each parcel that arrived, as "<order>/<parcel>"; the customers enrolled in the programme,
// their balances, and the award recorded for each order; the orders whose points were revoked. The events
// that reach a service: the order and parcel of each delivery the carrier published, the order of each
// order delivered or refunded, and when orders published each order delivered.
state orders = empty map
state dispatched = empty map
state arrived = empty set
state enrolled = empty set
state balances = empty map
state awards = empty map
state revoked = empty set
state parcel_order = empty map
state parcel_of = empty map
state delivered_order = empty map
state refunded_order = empty map
state published_at = empty map

random order_ids = earlier order_ids or text matching /[a-z0-9]{1,8}/
random customers = text matching /[ab]/
random totals = integer between 1 and 1000
random parcel_ids = text matching /p[0-9a-j]/
random parcel_lists = list of parcel_ids unique with length between 1 and 12
random delays = duration between 1s and 3m

// Every parcel of an order that orders took is on the bus: it answers 201 only once they are.
invariant parcels_published {
  all(
    all(
      {
        "source": "shop.orders",
        "detail-type": "ParcelDispatched",
        "detail": {"order": o, "parcel": p},
      } in eventbridge.shop
      for each p in orders[o]["parcels"]
    )
    for each o in orders
  )
}

action timestep(delay from delays) {
  do clock advance delay
}

action place(id from order_ids, customer from customers, total from totals, parcels from parcel_lists) {
  do http PUT "/orders/{id}" to orders.api with
    body {"customer": customer, "total": total, "parcels": parcels}
  when id in orders -> expect response with status 409, body {"error": "exists"}
  otherwise         -> {
    expect response with status 201, body {"id": id, "status": "dispatched"}
    for each p in parcels {
      expect eventbridge put to eventbridge.shop with
        source "shop.orders",
        detail_type "ParcelDispatched",
        detail {"order": id, "parcel": p}
      afterwards dispatched[{"order": id, "parcel": p}] becomes id
    }
    afterwards orders[id] becomes {
      "customer": customer,
      "total": total,
      "parcels": parcels,
      "status": "dispatched",
    }
  }
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" to orders.api
  when id in orders -> {
    expect response with status 200, body {"id": id, "status": orders[id]["status"]}
  }
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

action refund(o from one of orders) {
  do http POST "/orders/{o}/refund" to orders.api
  when orders[o]["status"] != "delivered" -> {
    expect response with status 409, body {"error": "not_delivered"}
  }
  otherwise                               -> {
    expect response with status 200, body {"id": o, "status": "refunded"}
    expect eventbridge put new r to eventbridge.shop with
      source "shop.orders",
      detail_type "OrderRefunded",
      detail {"order": o, "customer": orders[o]["customer"], "total": orders[o]["total"]}
    afterwards orders[o]["status"] becomes "refunded"
    afterwards refunded_order[r] becomes o
  }
}

// The carrier publishes each parcel it delivers; the rule `parcels` routes it to orders' inbox.
action carrier_delivers(parcel from one of dispatched) {
  do eventbridge put new e to eventbridge.shop with
    source "carrier.parcels",
    detail_type "ParcelDelivered",
    detail parcel
  afterwards parcel_order[e] becomes parcel["order"]
  afterwards parcel_of[e] becomes parcel["parcel"]
}

// orders receives each delivery from its inbox: at least once, in any order. Once every parcel of an order
// has arrived, it publishes the order delivered, and deletes the message once that is on the bus.
action parcel_arrives(e from one of parcel_order) {
  do sqs deliver e from sqs.inbox
  when parcel_of[e] not in orders[parcel_order[e]]["parcels"]                                                        -> {
    expect response with deleted true
  }
  when orders[parcel_order[e]]["status"] != "dispatched"                                                             -> {
    expect response with deleted true
  }
  when "{parcel_order[e]}/{parcel_of[e]}" in arrived                                                                 -> {
    expect response with deleted true
  }
  when all("{parcel_order[e]}/{q}" in arrived or q == parcel_of[e] for each q in orders[parcel_order[e]]["parcels"]) -> {
    expect response with
      deleted {
        "source": "shop.orders",
        "detail-type": "OrderDelivered",
        "detail": {
          "order": parcel_order[e],
          "customer": orders[parcel_order[e]]["customer"],
          "total": orders[parcel_order[e]]["total"],
        },
      } in eventbridge.shop
    expect eventbridge put new d to eventbridge.shop with
      source "shop.orders",
      detail_type "OrderDelivered",
      detail {
        "order": parcel_order[e],
        "customer": orders[parcel_order[e]]["customer"],
        "total": orders[parcel_order[e]]["total"],
      }
    afterwards "{parcel_order[e]}/{parcel_of[e]}" in arrived
    afterwards orders[parcel_order[e]]["status"] becomes "delivered"
    afterwards delivered_order[d] becomes parcel_order[e]
    afterwards published_at[d] becomes now
  }
  otherwise                                                                                                          -> {
    expect response with deleted true
    afterwards "{parcel_order[e]}/{parcel_of[e]}" in arrived
  }
}

action enroll(customer from customers) {
  do http PUT "/customers/{customer}" to ledger.api
  when customer in enrolled -> {
    expect response with status 200, body {"customer": customer, "balance": balances[customer]}
  }
  otherwise                 -> {
    expect response with status 200, body {"customer": customer, "balance": 0}
    afterwards customer in enrolled
    afterwards balances[customer] becomes 0
  }
}

action get_customer(customer from customers) {
  do http GET "/customers/{customer}" to ledger.api
  when customer in enrolled -> {
    expect response with status 200, body {"customer": customer, "balance": balances[customer]}
  }
  otherwise                 -> expect response with status 404, body {"error": "not_found"}
}

action get_award(o from one of orders) {
  do http GET "/entries/award-{o}" to ledger.api
  when o in awards -> expect response with status 200, body awards[o]
  otherwise        -> expect response with status 404, body {"error": "not_found"}
}

// The bus invokes loyalty with each large order delivered: at least once, in any order with refunds, and
// again after an invocation that failed. An award expires a year after the order was delivered.
action award(e from one of delivered_order) {
  do eventbridge deliver e to eventbridge.loyalty
  when delivered_order[e] in awards or delivered_order[e] in revoked -> {
    expect response with succeeded true
  }
  when orders[delivered_order[e]]["customer"] not in enrolled        -> {
    expect response with succeeded false
  }
  otherwise                                                          -> {
    expect response with succeeded true
    afterwards balances[orders[delivered_order[e]]["customer"]] becomes balances[orders[delivered_order[e]]["customer"]] + orders[delivered_order[e]]["total"]
    afterwards awards[delivered_order[e]] becomes {
      "id": "award-{delivered_order[e]}",
      "customer": orders[delivered_order[e]]["customer"],
      "points": orders[delivered_order[e]]["total"],
      "expires_at": unix_seconds(published_at[e] + 8760h),
    }
  }
}

// A refund revokes the order's award, and one that arrives first keeps the award from being made.
action revoke(e from one of refunded_order) {
  do eventbridge deliver e to eventbridge.loyalty
  when refunded_order[e] in revoked                          -> expect response with succeeded true
  when orders[refunded_order[e]]["customer"] not in enrolled -> expect response with succeeded false
  when refunded_order[e] in awards                           -> {
    expect response with succeeded true
    afterwards balances[orders[refunded_order[e]]["customer"]] becomes balances[orders[refunded_order[e]]["customer"]] - orders[refunded_order[e]]["total"]
    afterwards refunded_order[e] in revoked
  }
  otherwise                                                  -> {
    expect response with succeeded true
    afterwards refunded_order[e] in revoked
  }
}
