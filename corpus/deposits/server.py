"""Deposits paid through a payment provider with signed webhooks: the `deposits` reference service.

The behaviour is specified in SPEC.md. Each planted bug is a single `if VARIANT == ...` branch; with
`--variant correct` none of them is taken. Every bug shows only in behaviour the provider's contract allows
but a sandbox rarely shows.
"""

import argparse
import hashlib
import hmac
import http.client
import json
import re
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

VARIANTS = (
    "correct",
    "duplicate-credit",
    "late-processing",
    "unsigned-accepted",
    "retry-new-key",
    "declined-as-paid",
    "ordered-event-ids",
    "analytics-blocking",
)
MAX_AMOUNT = 1_000_000
TIMEOUT = 1.0  # seconds to wait for the provider or analytics
SIGNATURE = re.compile(r"t=(\d+),v1=([0-9a-f]{64})")

VARIANT = "correct"
PROVIDER: tuple[str, int] = ("provider.test", 80)
SECRET = b""
ANALYTICS: tuple[str, int] = ("analytics.test", 80)

lock = threading.Lock()
deposits: dict[str, dict] = {}  # by id: amount, status
balance = 0
last_event: dict[str, str] = {}  # ordered-event-ids: the id of the last event applied, by deposit
counter = 0


class Failure(Exception):
    def __init__(self, status: int, error: str) -> None:
        self.status, self.error = status, error


def reset() -> None:
    global balance, counter
    with lock:
        deposits.clear()
        last_event.clear()
        balance = counter = 0


def call(host: tuple[str, int], path: str, body: dict, headers: dict | None = None) -> tuple[int, dict]:
    """POSTs JSON and returns the status and the JSON body. Raises OSError (and its subclasses, such as a
    timeout) or http.client.HTTPException when there is no answer."""
    conn = http.client.HTTPConnection(*host, timeout=TIMEOUT)
    try:
        data = json.dumps(body).encode()
        conn.request("POST", path, body=data, headers={"Content-Type": "application/json", **(headers or {})})
        resp = conn.getresponse()
        raw = resp.read()
        return resp.status, (json.loads(raw) if raw else {})
    finally:
        conn.close()


def capture(event: str, properties: dict) -> None:
    try:
        call(ANALYTICS, "/capture", {"event": event, "properties": properties})
    except (OSError, http.client.HTTPException, ValueError):
        if VARIANT == "analytics-blocking":
            raise


def create_intent(deposit: str, amount: int) -> str:
    """Asks the provider for a payment intent; returns `accepted`, `declined` or `unknown`."""
    body = {"amount": amount, "currency": "dkk", "metadata": {"deposit": deposit}}
    for attempt in range(2):
        key = deposit
        if VARIANT == "retry-new-key" and attempt > 0:
            key = f"{deposit}-retry"
        try:
            status, _ = call(PROVIDER, "/v1/payment_intents", body, {"Idempotency-Key": key})
        except (OSError, http.client.HTTPException, ValueError):
            continue
        if status == 200:
            return "accepted"
        if status == 402:
            if VARIANT == "declined-as-paid":
                return "paid"
            return "declined"
    return "unknown"


def create(body: bytes) -> tuple[int, dict]:
    global balance, counter
    try:
        req = json.loads(body)
    except ValueError:
        raise Failure(400, "invalid_amount")
    amount = req.get("amount") if isinstance(req, dict) and set(req) == {"amount"} else None
    if type(amount) is not int or not 1 <= amount <= MAX_AMOUNT:
        raise Failure(400, "invalid_amount")
    with lock:
        counter += 1
        deposit = f"dep_{counter}"
        deposits[deposit] = {"amount": amount, "status": "pending"}
    outcome = create_intent(deposit, amount)
    with lock:
        d = deposits[deposit]
        if outcome == "declined":
            d["status"] = "failed"
        elif outcome == "paid":
            d["status"] = "succeeded"
            balance += amount
        status = d["status"]
    capture("deposit_created", {"amount": amount, "status": status})
    return (202 if outcome == "unknown" else 201), {"id": deposit, "amount": amount, "status": status}


def verify(header: str | None, body: bytes) -> bool:
    if VARIANT == "unsigned-accepted":
        return True
    m = SIGNATURE.fullmatch(header or "")
    if not m:
        return False
    expected = hmac.new(SECRET, m.group(1).encode() + b"." + body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, m.group(2))


def webhook(header: str | None, body: bytes) -> tuple[int, dict | None]:
    global balance
    if not verify(header, body):
        raise Failure(400, "invalid_signature")
    try:
        event = json.loads(body)
        kind, deposit = event["type"], event["data"]["object"]["metadata"]["deposit"]
    except (ValueError, KeyError, TypeError):
        return 204, None
    succeeded = None
    with lock:
        d = deposits.get(deposit)
        if d is None:
            return 204, None
        if VARIANT == "ordered-event-ids":
            if deposit in last_event and event["id"] < last_event[deposit]:
                return 204, None
            last_event[deposit] = event["id"]
        final = d["status"] != "pending"
        if kind == "payment_intent.processing":
            if VARIANT == "late-processing":
                d["status"] = "pending"
        elif kind == "payment_intent.succeeded":
            if not final or (VARIANT == "duplicate-credit" and d["status"] == "succeeded"):
                d["status"] = "succeeded"
                balance += d["amount"]
                succeeded = d["amount"]
        elif kind == "payment_intent.payment_failed":
            if not final:
                d["status"] = "failed"
    if succeeded is not None:
        capture("deposit_succeeded", {"amount": succeeded})
    return 204, None


def route(method: str, path: str, headers, body: bytes) -> tuple[int, dict | None]:
    if method == "POST" and path == "/deposits":
        return create(body)
    if method == "GET" and path.startswith("/deposits/"):
        deposit = path[len("/deposits/") :]
        with lock:
            d = deposits.get(deposit)
            if d is None:
                raise Failure(404, "not_found")
            return 200, {"id": deposit, **d}
    if method == "GET" and path == "/balance":
        with lock:
            return 200, {"balance": balance}
    if method == "POST" and path == "/webhooks/provider":
        return webhook(headers.get("Provider-Signature"), body)
    raise Failure(404, "not_found")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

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


def host(url: str) -> tuple[str, int]:
    """`http://<host>[:<port>]` as its host and port."""
    parts = urlsplit(url)
    if parts.scheme != "http" or not parts.hostname or parts.path not in ("", "/"):
        raise argparse.ArgumentTypeError(f"not an http URL without a path: {url}")
    return parts.hostname, parts.port or 80


def main() -> None:
    global VARIANT, PROVIDER, SECRET, ANALYTICS
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="0 picks a free port")
    parser.add_argument("--variant", choices=VARIANTS, default="correct")
    parser.add_argument("--provider", type=host, default=PROVIDER, help="http://<host>:<port> of the provider")
    parser.add_argument("--provider-secret", required=True, help="the key that signs the provider's webhooks")
    parser.add_argument("--analytics", type=host, default=ANALYTICS, help="http://<host>:<port> of analytics")
    args = parser.parse_args()
    VARIANT, PROVIDER, ANALYTICS = args.variant, args.provider, args.analytics
    SECRET = args.provider_secret.encode()

    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    print(f"listening on {server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
