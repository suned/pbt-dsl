// A warehouse that reserves stock for orders it receives from an SQS queue, and asks for each reserved line
// to be shipped on a FIFO queue (SPEC.md).
service fulfilment {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}"]
  env AWS_ENDPOINT_URL_SQS = "http://{sqs}"
  env AWS_REGION = "eu-west-1"
  env AWS_ACCESS_KEY_ID = "test"
  env AWS_SECRET_ACCESS_KEY = "test"
  env ORDERS_QUEUE_URL = "http://{sqs}/000000000000/orders"
  env SHIPMENTS_QUEUE_URL = "http://{sqs}/000000000000/shipments.fifo"
  ready_timeout = 20s

  platform server {
    port api = 8080
  }
}

// SQS, imitated by the framework: whatever its contract allows is a choice.
dependency sqs {
  imitate sqs at "sqs.test:80"

  queue orders {
    visibility_timeout = 30s
  }

  queue shipments {
    name = "shipments.fifo"
    fifo = true
  }
}

// The quantity available of each SKU, and every order the service has a record of. The messages other
// services sent to the orders queue: the order, lines and shipments of each placement, the order of each
// cancellation, and every message that is neither.
state stock = empty map
state orders = empty map
state placed_order = empty map
state placed_lines = empty map
state placed_shipments = empty map
state cancelled_order = empty map
state others = empty set

// Few SKUs and orders and small quantities, so that orders name SKUs with stock, messages name the same
// orders, and two orders' lines can be alike. SPEC.md allows any SKU of /[A-Za-z0-9_-]{1,32}/, any order id
// of /[A-Za-z0-9_-]{1,64}/, stock up to 1000000 and a line's quantity up to 1000; invalid values are drawn
// from all of them.
random skus = text matching /[A-B]/
random order_ids = text matching /[A-C]/
random levels = integer between 0 and 10
random quantities = integer between 0 and 1000000
random placed = {
  "type": "placed",
  "order": order_ids,
  "lines": list of {"sku": skus, "quantity": integer between 1 and 3} unique by "sku" with length between 1 and 2,
}
random cancelled = {"type": "cancelled", "order": order_ids}

// A placement of any order, for what is one change away from one.
random any_placement = {
  "type": "placed",
  "order": text matching /[A-Za-z0-9_-]{1,64}/,
  "lines": list of {"sku": text matching /[A-Za-z0-9_-]{1,32}/, "quantity": integer between 1 and 1000} unique by "sku" with length between 1 and 10,
}

// Never a message: a message is a JSON object.
random not_json = text matching /[a-z ]{1,8}/

action set_stock(sku from skus, quantity from levels) {
  do http PUT "/stock/{sku}" to fulfilment.api with body {"quantity": quantity}
  expect response with status 200, body {"sku": sku, "available": quantity}
  afterwards stock[sku] becomes quantity
}

action set_invalid_stock(sku from skus, quantity from invalid quantities) {
  do http PUT "/stock/{sku}" to fulfilment.api with body {"quantity": quantity}
  expect response with status 400, body {"error": "invalid_quantity"}
}

action get_stock(sku from skus) {
  do http GET "/stock/{sku}" to fulfilment.api
  when sku in stock -> expect response with status 200, body {"sku": sku, "available": stock[sku]}
  otherwise         -> expect response with status 200, body {"sku": sku, "available": 0}
}

action get_order(id from order_ids) {
  do http GET "/orders/{id}" to fulfilment.api
  when id in orders -> {
    expect response with status 200, body {"id": id, "status": orders[id]["status"]}
  }
  otherwise         -> expect response with status 404, body {"error": "not_found"}
}

// Other services send orders to the orders queue.
action place(placement from placed) {
  do sqs send new m to sqs.orders with body placement
  afterwards placed_order[m] becomes placement["order"]
  afterwards placed_lines[m] becomes placement["lines"]
  // The shipment the service must send for each line, if it reserves the order.
  afterwards placed_shipments[m] becomes [
    {
      "order": placement["order"],
      "sku": l["sku"],
      "quantity": l["quantity"],
    } for each l in placement["lines"]
  ]
}

action cancel(cancellation from cancelled) {
  do sqs send new m to sqs.orders with body cancellation
  afterwards cancelled_order[m] becomes cancellation["order"]
}

action send_invalid(body from invalid any_placement) {
  do sqs send new m to sqs.orders with body body
  afterwards m in others
}

action send_text(body from not_json) {
  do sqs send new m to sqs.orders with body body
  afterwards m in others
}

// SQS delivers a placement: at least once, in any order, perhaps with others in one receive. The service
// sends a shipment for each line of a reserved order, and deletes the placement once they are all in the
// shipments queue.
action placement(m from one of placed_order) {
  do sqs deliver m from sqs.orders
  // An order already reserved, by this message or another: nothing is taken, and its shipments are sent
  // again; the FIFO queue drops those it has. The message is deleted once they are all in the queue.
  when placed_order[m] in orders and orders[placed_order[m]]["status"] == "reserved"             -> {
    expect response with
      deleted all(s in sqs.shipments for each s in orders[placed_order[m]]["shipments"])
    for each s in orders[placed_order[m]]["shipments"] {
      expect sqs send to sqs.shipments with body s, group placed_order[m]
    }
  }
  // Rejected, or cancelled before or after it was placed.
  when placed_order[m] in orders                                                                 -> {
    expect response with deleted true
  }
  // Every line's quantity is available: the stock is taken, and a shipment sent for each line.
  when all(l["sku"] in stock and l["quantity"] <= stock[l["sku"]] for each l in placed_lines[m]) -> {
    // Deleted exactly when every shipment of the order is in the shipments queue.
    expect response with deleted all(s in sqs.shipments for each s in placed_shipments[m])
    for each s in placed_shipments[m] {
      expect sqs send to sqs.shipments with body s, group placed_order[m]
    }
    for each l in placed_lines[m] {
      afterwards stock[l["sku"]] becomes stock[l["sku"]] - l["quantity"]
    }
    afterwards orders[placed_order[m]] becomes {
      "status": "reserved",
      "lines": placed_lines[m],
      "shipments": placed_shipments[m],
    }
  }
  otherwise                                                                                      -> {
    expect response with deleted true
    afterwards orders[placed_order[m]] becomes {
      "status": "rejected",
      "lines": placed_lines[m],
      "shipments": [],
    }
  }
}

// A cancellation that comes before its placement is remembered, and the placement ignored.
action cancellation(m from one of cancelled_order) {
  do sqs deliver m from sqs.orders
  when cancelled_order[m] not in orders                   -> {
    expect response with deleted true
    afterwards orders[cancelled_order[m]] becomes {
      "status": "cancelled",
      "lines": [],
      "shipments": [],
    }
  }
  when orders[cancelled_order[m]]["status"] == "reserved" -> {
    expect response with deleted true
    for each l in orders[cancelled_order[m]]["lines"] {
      afterwards stock[l["sku"]] becomes stock[l["sku"]] + l["quantity"]
    }
    afterwards orders[cancelled_order[m]]["status"] becomes "cancelled"
  }
  otherwise                                               -> {
    expect response with deleted true
    afterwards orders[cancelled_order[m]]["status"] becomes "cancelled"
  }
}

// Anything else is deleted and changes nothing, and the service goes on receiving. The bound leaves room for
// the service's second of waiting after SQS was unreachable, as it is while a VM is saved.
action invalid_message(m from one of others) {
  do sqs deliver m from sqs.orders
  expect response within 3s with deleted true
}
