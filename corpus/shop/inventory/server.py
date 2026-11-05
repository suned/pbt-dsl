"""Stock and prices of a shop, and reservations against them: the `inventory` service of the `shop` entry.

The behaviour is specified in ../SPEC.md. Every service of the entry accepts every variant of the entry, and
each planted bug is a single `if VARIANT == ...` branch in the service it belongs to; with `--variant
correct`, or a variant that belongs to another service, none of this service's is taken.
"""

import argparse
import json
import re
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote, urlsplit

VARIANTS = (
    "correct",
    "no-release-on-refusal",
    "stale-price",
    "charge-unit-price",
    "oversell",
    "exact-balance-declined",
    "refund-not-idempotent",
    "retry-new-key",
)
TEXT = re.compile(r"[A-Za-z0-9_-]{1,32}")
ORDER = re.compile(r"[A-Za-z0-9_-]{1,64}")
MAX_QUANTITY = 1_000_000
MAX_PRICE = 100_000

VARIANT = "correct"

lock = threading.Lock()
stock: dict[str, dict] = {}  # by SKU: available, price, and level, the quantity last set
reservations: dict[str, dict] = {}  # by order: sku, quantity, held


class Failure(Exception):
    def __init__(self, status: int, error: str) -> None:
        self.status, self.error = status, error


def reset() -> None:
    with lock:
        stock.clear()
        reservations.clear()


def is_count(v: object, low: int, high: int) -> bool:
    return type(v) is int and low <= v <= high


def put_stock(sku: str, body: bytes) -> tuple[int, dict]:
    try:
        req = json.loads(body)
    except ValueError:
        raise Failure(400, "invalid_stock")
    if (
        not TEXT.fullmatch(sku)
        or not isinstance(req, dict)
        or set(req) != {"quantity", "price"}
        or not is_count(req["quantity"], 0, MAX_QUANTITY)
        or not is_count(req["price"], 1, MAX_PRICE)
    ):
        raise Failure(400, "invalid_stock")
    with lock:
        stock[sku] = {"available": req["quantity"], "price": req["price"], "level": req["quantity"]}
        return 200, {"sku": sku, "available": req["quantity"], "price": req["price"]}


def get_stock(sku: str) -> tuple[int, dict]:
    with lock:
        s = stock.get(sku)
        if s is None:
            raise Failure(404, "not_found")
        return 200, {"sku": sku, "available": s["available"], "price": s["price"]}


def reserve(body: bytes) -> tuple[int, dict]:
    try:
        req = json.loads(body)
    except ValueError:
        raise Failure(400, "invalid_reservation")
    if (
        not isinstance(req, dict)
        or set(req) != {"order", "sku", "quantity"}
        or not isinstance(req["order"], str)
        or not ORDER.fullmatch(req["order"])
        or not isinstance(req["sku"], str)
        or not is_count(req["quantity"], 1, MAX_QUANTITY)
    ):
        raise Failure(400, "invalid_reservation")
    order, sku, quantity = req["order"], req["sku"], req["quantity"]
    with lock:
        r = reservations.get(order)
        if r is not None:
            return 201, {"order": order, "sku": r["sku"], "quantity": r["quantity"]}
        s = stock.get(sku)
        if s is None:
            raise Failure(404, "not_found")
        limit = s["level"] if VARIANT == "oversell" else s["available"]
        if quantity > limit:
            raise Failure(409, "out_of_stock")
        s["available"] -= quantity
        reservations[order] = {"sku": sku, "quantity": quantity, "held": True}
        return 201, {"order": order, "sku": sku, "quantity": quantity}


def release(order: str) -> tuple[int, None]:
    with lock:
        r = reservations.get(order)
        if r is not None and r["held"]:
            r["held"] = False
            stock[r["sku"]]["available"] += r["quantity"]
    return 204, None


def route(method: str, path: str, body: bytes) -> tuple[int, dict | None]:
    if path.startswith("/stock/"):
        sku = unquote(path[len("/stock/") :])
        if method == "PUT":
            return put_stock(sku, body)
        if method == "GET":
            return get_stock(sku)
    if method == "POST" and path == "/reservations":
        return reserve(body)
    if method == "DELETE" and path.startswith("/reservations/"):
        return release(unquote(path[len("/reservations/") :]))
    raise Failure(404, "not_found")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_PUT(self) -> None:
        self.dispatch("PUT")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def dispatch(self, method: str) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        try:
            status, data = route(method, urlsplit(self.path).path, body)
        except Failure as f:
            status, data = f.status, {"error": f.error}
        except Exception:
            status, data = 500, {"error": "internal"}
        raw = json.dumps(data).encode() if data is not None else b""
        self.send_response(status)
        if raw:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, format: str, *args: object) -> None:
        pass


def main() -> None:
    global VARIANT
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="0 picks a free port")
    parser.add_argument("--variant", choices=VARIANTS, default="correct")
    args = parser.parse_args()
    VARIANT = args.variant

    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    print(f"listening on {server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
