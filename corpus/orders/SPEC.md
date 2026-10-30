# orders

Orders over HTTP, each a nested JSON document that the service validates and stores. It exercises what
the other entries do not: structured input. Every planted bug is reached only by a request body with a
particular structure: an array of a certain length, a field of the wrong type, a field that is `null` or
missing, a field that is not allowed, repeated elements, text outside ASCII, or elements in an order that
is not sorted. A generator that draws only flat values of the right type finds none of them.

## Interface

Request and response bodies are JSON (`application/json`). Order ids are positive integers chosen by the
service. A failed request answers with `{"error": <code>}`, where the code is one of those below.

| Request | Response |
|---|---|
| `POST /orders` with an order (below) | `201 {"id": <id>, "status": "open", "total": <total>}`. The id has never been returned before. |
| `GET /orders/<id>` | `200` with the order as it was sent, plus `"id"`, `"status"` and `"total"` |
| `POST /orders/<id>/cancel` | `200 {"id": <id>, "status": "cancelled"}`, or `409 already_cancelled` if it was cancelled before |
| `GET /orders` | `200 {"orders": [...]}`, one `{"id": <id>, "status": <status>, "total": <total>}` for each order, in the order they were created |

`cancel` ignores its body. A cancelled order is still returned by `GET`, with `"status": "cancelled"`.

## An order

An order is a JSON object with these fields, and no others:

| Field | Value |
|---|---|
| `customer` | required. An object with exactly the fields `name`, text of 1 to 50 characters, and `email`, text of at most 100 characters with exactly one `@`, at least one character before it and after it, and no space, tab, carriage return or line feed. |
| `items` | required. An array of 1 to 10 items. Each item is an object with exactly the fields `sku`, text matching `[A-Z]{3}-[0-9]{3}`, `quantity`, an integer from 1 to 99, and `unit_price`, an integer from 0 to 100000. No two items have the same `sku`. |
| `shipping` | required. One of `"pickup"`, `"standard"` and `"express"`. |
| `address` | required when `shipping` is `"standard"` or `"express"`, and not allowed when it is `"pickup"`. An object with exactly the fields `line`, text of 1 to 100 characters, and `country`, one of `"DK"`, `"DE"`, `"NO"` and `"SE"`. |
| `note` | optional. Text of at most 200 characters, possibly empty. |

- **Text** is a JSON string. Its length is counted in characters (Unicode code points), not bytes. A
  string that contains an escaped lone surrogate, such as `"\ud800"`, is not text.
- **An integer** is a JSON number without a fraction or an exponent. `1.0`, `1e0`, `"1"` and `true` are
  not integers.
- **Optional** means the field may be left out. `null` is never a valid value, for any field.
- An object with the same field twice is not valid.

The order's **total** is the sum, over its items, of `quantity` times `unit_price`.

`GET /orders/<id>` returns the fields of the order exactly as they were sent, with the items in the order
they were sent, and the optional fields only if they were sent. The order in which a JSON object lists its
fields does not matter.

## Errors

Errors are checked in this order, and the first that applies is the answer:

1. `404 not_found`: the method and path are not one of those above, or the path names an order that does
   not exist. A path whose id is not a positive integer in decimal without leading zeros is also
   `404 not_found`.
2. `400 invalid_request`: for `POST /orders`, the body is not valid JSON, or not an order as described
   above.
3. `409 already_cancelled`: as in the table.

## State

The service starts with no orders and loses them when the process exits. After any sequence of requests:

- an order's fields are those it was created with, and only `cancel` changes its status;
- ids are never reused;
- `GET /orders` lists every order ever created, cancelled or not;
- no request returns a `5xx` status.

## Running

```sh
devbox run -- python3 corpus/orders/server.py --port 0 --variant correct   # from the repository root
```

The server prints `listening on <port>` as its first line. `--variant` selects a planted bug. The variants
and their expected failures are listed in [`expected.json`](expected.json).

In `expected.json`, a `create` step's `order` is the request body, as JSON. Another step names an order
by the `create` step that created it: `"order": 1` is the order the first `create` returned, whatever its
id. A `create` step's expected id is `"new"`: an id not returned before.
