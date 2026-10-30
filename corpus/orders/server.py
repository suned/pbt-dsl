"""Orders as nested JSON documents over HTTP: the `orders` reference service.

The behaviour is specified in SPEC.md. Each planted bug is a single `if VARIANT == ...` branch; with
`--variant correct` none of them is taken.
"""

import argparse
import json
import re
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

VARIANTS = (
    "correct",
    "empty-items",
    "ten-items",
    "bool-quantity",
    "null-note",
    "express-address",
    "nested-extra",
    "byte-length",
    "sorted-items",
    "duplicate-sku",
)
ORDER = re.compile(r"/orders/([1-9][0-9]*)")
CANCEL = re.compile(r"/orders/([1-9][0-9]*)/cancel")
SKU = re.compile(r"[A-Z]{3}-[0-9]{3}")
SHIPPING = ("pickup", "standard", "express")
COUNTRIES = ("DK", "DE", "NO", "SE")

VARIANT = "correct"
orders: dict[int, dict] = {}
next_id = 1


class Failure(Exception):
    def __init__(self, status: int, code: str) -> None:
        self.status, self.code = status, code


def invalid() -> Failure:
    return Failure(400, "invalid_request")


def fields(value: object, required: set[str], optional: set[str] = set(), nested: bool = True) -> dict:
    """`value` as an object with all of `required`, any of `optional` and no other fields."""
    if not isinstance(value, dict):
        raise invalid()
    if not required <= value.keys():
        raise invalid()
    if VARIANT == "nested-extra" and nested:
        return value
    if not value.keys() <= required | optional:
        raise invalid()
    return value


def text(value: object, shortest: int, longest: int) -> str:
    if not isinstance(value, str):
        raise invalid()
    try:
        encoded = value.encode("utf-8")
    except UnicodeEncodeError:
        raise invalid() from None
    length = len(encoded) if VARIANT == "byte-length" else len(value)
    if not shortest <= length <= longest:
        raise invalid()
    return value


def integer(value: object, lowest: int, highest: int) -> int:
    if not isinstance(value, int):
        raise invalid()
    if isinstance(value, bool) and VARIANT != "bool-quantity":
        raise invalid()
    if not lowest <= value <= highest:
        raise invalid()
    return value


def customer(value: object) -> None:
    c = fields(value, {"name", "email"})
    text(c["name"], 1, 50)
    email = text(c["email"], 3, 100)
    local, _, domain = email.partition("@")
    if not 1 <= len(local) <= 64 or not 1 <= len(domain) <= 35 or "@" in domain:
        raise invalid()
    if any(ch in email for ch in " \t\r\n"):
        raise invalid()


def item(value: object) -> None:
    i = fields(value, {"sku", "quantity", "unit_price"})
    if not SKU.fullmatch(text(i["sku"], 7, 7)):
        raise invalid()
    integer(i["quantity"], 1, 99)
    integer(i["unit_price"], 0, 100000)


def items(value: object) -> None:
    if not isinstance(value, list):
        raise invalid()
    shortest = 0 if VARIANT == "empty-items" else 1
    longest = 9 if VARIANT == "ten-items" else 10
    if not shortest <= len(value) <= longest:
        raise invalid()
    for i in value:
        item(i)
    skus = [i["sku"] for i in value]
    if len(set(skus)) != len(skus) and VARIANT != "duplicate-sku":
        raise invalid()


def address(value: object) -> None:
    a = fields(value, {"line", "country"})
    text(a["line"], 1, 100)
    if a["country"] not in COUNTRIES:
        raise invalid()


def validate(order: object) -> dict:
    o = fields(order, {"customer", "items", "shipping"}, {"address", "note"}, nested=False)
    customer(o["customer"])
    items(o["items"])
    if not isinstance(o["shipping"], str) or o["shipping"] not in SHIPPING:
        raise invalid()
    if o["shipping"] == "pickup":
        if "address" in o:
            raise invalid()
    elif "address" in o:
        address(o["address"])
    elif o["shipping"] == "standard" or VARIANT != "express-address":
        raise invalid()
    if "note" in o:
        if VARIANT == "null-note":
            # The note is trimmed before it is checked.
            text(o["note"].strip(), 0, 200)
        else:
            text(o["note"], 0, 200)
    return o


def summary(id: int) -> dict:
    o = orders[id]
    return {"id": id, "status": o["status"], "total": o["total"]}


def create(body: object) -> tuple[int, object]:
    global next_id
    order = validate(body)
    total = sum(i["quantity"] * i["unit_price"] for i in order["items"])
    id = next_id
    next_id += 1
    orders[id] = {"order": order, "status": "open", "total": total}
    return 201, summary(id)


def get(id: int) -> tuple[int, object]:
    order = dict(orders[id]["order"])
    if VARIANT == "sorted-items":
        order["items"] = sorted(order["items"], key=lambda i: i["sku"])
    return 200, {**order, **summary(id)}


def cancel(id: int) -> tuple[int, object]:
    if orders[id]["status"] == "cancelled":
        raise Failure(409, "already_cancelled")
    orders[id]["status"] = "cancelled"
    return 200, {"id": id, "status": "cancelled"}


def existing(m: re.Match) -> int:
    id = int(m.group(1))
    if id not in orders:
        raise Failure(404, "not_found")
    return id


def route(method: str, path: str, read_body) -> tuple[int, object]:
    if path == "/orders" and method == "POST":
        return create(read_body())
    if path == "/orders" and method == "GET":
        return 200, {"orders": [summary(id) for id in orders]}
    if (m := ORDER.fullmatch(path)) and method == "GET":
        return get(existing(m))
    if (m := CANCEL.fullmatch(path)) and method == "POST":
        return cancel(existing(m))
    raise Failure(404, "not_found")


def unique(pairs: list[tuple[str, object]]) -> dict:
    """An object hook that refuses an object with the same field twice."""
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("repeated field")
    return result


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def do_PUT(self) -> None:
        self.dispatch("PUT")

    def do_PATCH(self) -> None:
        self.dispatch("PATCH")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def dispatch(self, method: str) -> None:
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        try:
            status, body = route(method, self.path, lambda: self.parse(raw))
        except Failure as f:
            status, body = f.status, {"error": f.code}
        except Exception:
            status, body = 500, {"error": "internal"}
        self.respond(status, body)

    @staticmethod
    def parse(raw: bytes) -> object:
        try:
            return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
        except ValueError:
            raise invalid() from None

    def respond(self, status: int, body: object) -> None:
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, format: str, *args: object) -> None:
        pass


def main() -> None:
    global VARIANT
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="0 picks a free port")
    parser.add_argument("--variant", choices=VARIANTS, default="correct")
    args = parser.parse_args()
    VARIANT = args.variant

    server = HTTPServer(("127.0.0.1", args.port), Handler)
    print(f"listening on {server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
