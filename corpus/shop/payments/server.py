"""Customers' accounts, and the charges and refunds made against them: the `payments` service of the `shop`
entry.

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
MAX_BALANCE = 10_000_000

VARIANT = "correct"

lock = threading.Lock()
accounts: dict[str, int] = {}  # by account: balance
applied: dict[str, tuple[int, dict]] = {}  # by idempotency key: the answer
charges: list[dict] = []  # order, account, amount, refunded


class Failure(Exception):
    def __init__(self, status: int, error: str) -> None:
        self.status, self.error = status, error


def reset() -> None:
    with lock:
        accounts.clear()
        applied.clear()
        charges.clear()


def is_count(v: object, low: int, high: int) -> bool:
    return type(v) is int and low <= v <= high


def put_account(account: str, body: bytes) -> tuple[int, dict]:
    try:
        req = json.loads(body)
    except ValueError:
        raise Failure(400, "invalid_balance")
    if (
        not TEXT.fullmatch(account)
        or not isinstance(req, dict)
        or set(req) != {"balance"}
        or not is_count(req["balance"], 0, MAX_BALANCE)
    ):
        raise Failure(400, "invalid_balance")
    with lock:
        accounts[account] = req["balance"]
        return 200, {"account": account, "balance": req["balance"]}


def get_account(account: str) -> tuple[int, dict]:
    with lock:
        if account not in accounts:
            raise Failure(404, "not_found")
        return 200, {"account": account, "balance": accounts[account]}


def charge(key: str | None, body: bytes) -> tuple[int, dict]:
    try:
        req = json.loads(body)
    except ValueError:
        raise Failure(400, "invalid_charge")
    if (
        not isinstance(req, dict)
        or set(req) != {"order", "account", "amount"}
        or not isinstance(req["order"], str)
        or not ORDER.fullmatch(req["order"])
        or not isinstance(req["account"], str)
        or not is_count(req["amount"], 1, MAX_BALANCE)
    ):
        raise Failure(400, "invalid_charge")
    order, account, amount = req["order"], req["account"], req["amount"]
    with lock:
        if key is not None and key in applied:
            return applied[key]
        if account not in accounts:
            answer = 404, {"error": "unknown_account"}
        elif amount > accounts[account] or (VARIANT == "exact-balance-declined" and amount == accounts[account]):
            answer = 402, {"error": "insufficient_funds"}
        else:
            accounts[account] -= amount
            charges.append({"order": order, "account": account, "amount": amount, "refunded": False})
            answer = 201, {"order": order, "account": account, "amount": amount}
        if key is not None:
            applied[key] = answer
        return answer


def refund(body: bytes) -> tuple[int, dict]:
    try:
        req = json.loads(body)
    except ValueError:
        raise Failure(400, "invalid_refund")
    if not isinstance(req, dict) or set(req) != {"order"} or not isinstance(req["order"], str):
        raise Failure(400, "invalid_refund")
    order = req["order"]
    with lock:
        made = [c for c in charges if c["order"] == order]
        if not made:
            raise Failure(404, "not_found")
        for c in made:
            if not c["refunded"] or VARIANT == "refund-not-idempotent":
                c["refunded"] = True
                accounts[c["account"]] = accounts.get(c["account"], 0) + c["amount"]
        return 200, {"order": order, "amount": sum(c["amount"] for c in made)}


def route(method: str, path: str, headers, body: bytes) -> tuple[int, dict | None]:
    if path.startswith("/accounts/"):
        account = unquote(path[len("/accounts/") :])
        if method == "PUT":
            return put_account(account, body)
        if method == "GET":
            return get_account(account)
    if method == "POST" and path == "/charges":
        return charge(headers.get("Idempotency-Key"), body)
    if method == "POST" and path == "/refunds":
        return refund(body)
    raise Failure(404, "not_found")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_PUT(self) -> None:
        self.dispatch("PUT")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def dispatch(self, method: str) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        try:
            status, data = route(method, urlsplit(self.path).path, self.headers, body)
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
