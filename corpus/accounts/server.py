"""Bank accounts over HTTP with JSON bodies: the `accounts` reference service.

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
    "zero-deposit",
    "exact-withdraw",
    "self-transfer",
    "reused-id",
    "thousands",
)
ACCOUNT = re.compile(r"/accounts/([0-9]+)")
ACTION = re.compile(r"/accounts/([0-9]+)/(deposit|withdraw)")

VARIANT = "correct"
balances: dict[int, int] = {}
next_id = 1


class Failure(Exception):
    def __init__(self, status: int, code: str) -> None:
        self.status, self.code = status, code


def balance(b: int) -> int | str:
    """A balance as it appears in a response."""
    if VARIANT == "thousands" and b >= 1000:
        return f"{b:,}"
    return b


def field(body: object, name: str) -> int:
    if not isinstance(body, dict) or name not in body:
        raise Failure(400, "invalid_request")
    value = body[name]
    if not isinstance(value, int) or isinstance(value, bool):
        raise Failure(400, "invalid_request")
    return value


def amount(body: object) -> int:
    n = field(body, "amount")
    if n < 0 if VARIANT == "zero-deposit" else n <= 0:
        raise Failure(400, "invalid_amount")
    return n


def account(id: int) -> int:
    if id not in balances:
        raise Failure(404, "not_found")
    return id


def open_account() -> tuple[int, object]:
    global next_id
    if VARIANT == "reused-id":
        id = len(balances) + 1
    else:
        id = next_id
        next_id += 1
    balances[id] = 0
    return 201, {"id": id, "balance": balance(0)}


def get(id: int) -> tuple[int, object]:
    return 200, {"id": id, "balance": balance(balances[account(id)])}


def deposit(id: int, body: object) -> tuple[int, object]:
    n = amount(body)
    balances[account(id)] += n
    return 200, {"balance": balance(balances[id])}


def withdraw(id: int, body: object) -> tuple[int, object]:
    n = amount(body)
    account(id)
    if n >= balances[id] if VARIANT == "exact-withdraw" else n > balances[id]:
        raise Failure(409, "insufficient_funds")
    balances[id] -= n
    return 200, {"balance": balance(balances[id])}


def transfer(body: object) -> tuple[int, object]:
    source, target = field(body, "from"), field(body, "to")
    n = amount(body)
    account(source)
    account(target)
    if n > balances[source]:
        raise Failure(409, "insufficient_funds")
    if VARIANT == "self-transfer":
        # Both balances are read before either is written.
        new_source, new_target = balances[source] - n, balances[target] + n
        balances[source] = new_source
        balances[target] = new_target
    else:
        balances[source] -= n
        balances[target] += n
    return 200, {"from_balance": balance(balances[source]), "to_balance": balance(balances[target])}


def close(id: int) -> tuple[int, object]:
    if balances[account(id)] != 0:
        raise Failure(409, "balance_not_zero")
    del balances[id]
    return 204, None


def route(method: str, path: str, body: object) -> tuple[int, object]:
    if path == "/accounts" and method == "POST":
        return open_account()
    if path == "/transfers" and method == "POST":
        return transfer(body)
    if (m := ACCOUNT.fullmatch(path)) and method in ("GET", "DELETE"):
        id = int(m.group(1))
        return get(id) if method == "GET" else close(id)
    if (m := ACTION.fullmatch(path)) and method == "POST":
        id = int(m.group(1))
        return deposit(id, body) if m.group(2) == "deposit" else withdraw(id, body)
    raise Failure(404, "not_found")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def dispatch(self, method: str) -> None:
        try:
            status, body = route(method, self.path, self.read_body())
        except Failure as f:
            status, body = f.status, {"error": f.code}
        except Exception:
            status, body = 500, {"error": "internal"}
        self.respond(status, body)

    def read_body(self) -> object:
        length = int(self.headers.get("Content-Length") or 0)
        if length == 0:
            return None
        try:
            return json.loads(self.rfile.read(length))
        except ValueError:
            return None

    def respond(self, status: int, body: object) -> None:
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        if body is not None:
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
