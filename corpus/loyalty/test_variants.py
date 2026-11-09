"""Checks the loyalty corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against fresh services and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the outcome that expected.json records. Every bug must also agree with
the model on the happy path, where each event is put once and arrives once, in order, at once.

This file plays the infrastructure. EventBridge is a local server for `PutEvents` over AWS JSON 1.1: at
most ten entries in a call, refusing a larger one as a whole with `ValidationException`. It applies the two
rules of SPEC.md itself: the carrier's `ParcelDelivered` events go to the inbox queue, transformed to
`{"order", "parcel"}`, and orders' `OrderDelivered` and `OrderRefunded` events for a total of 100 or more go
to loyalty. SQS is a local server for the part of AWS JSON 1.0 that orders uses: `ReceiveMessage`, held as
a long poll until a step hands it messages, and `DeleteMessage`. The Lambda platform is played as in
referrals' self-check: a Runtime API server and the function's process for each execution environment.
The services are built for the host with `go build`.

The service's clock cannot be moved from here, so time is told relative to it. An event's `time` is the
moment loyalty is first invoked with it, less the seconds `advance` steps moved since it was put, and an
award's `expires_at` is reported as `expires_in`, the seconds from its event's `time`.

Steps, each with its outcome:

- `{"op": "place", "id", "customer", "total", "parcels"}`: `PUT /orders/<id>`. `{"op": "get_order",
  "id"}`, `{"op": "refund", "id"}`. Outcome: `{"status", "body", "put": [<event>, ...]}`, the events orders
  got onto the bus during the request, each as `{"source", "detail-type", "detail"}`.
- `{"op": "put", "id", "order", "parcel"}`: the carrier puts a `ParcelDelivered` event, which the rule
  routes to the inbox. Outcome: `{"routed": <id>}`.
- `{"op": "inbox", "messages": [<id>, ...]}`: orders' waiting receive gets these carrier events' messages,
  in this order; delivering one twice is SQS delivering it again. Outcome: `{"deleted": [<id>, ...],
  "put": [<event>, ...]}`.
- `{"op": "invoke", "event": "delivered/<order>" | "refunded/<order>"}`: loyalty is invoked
  asynchronously with orders' event of that kind for that order. Outcome: `{"succeeded": <bool>}`.
- `{"op": "enroll", "customer"}`, `{"op": "get_customer", "customer"}`: requests to ledger. `{"op":
  "get_award", "order"}`: `GET /entries/award-<order>`. Outcome: `{"status", "body"}`.
- `{"op": "advance", "seconds"}`: time passes. Outcome: `{}`.
"""

import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
import threading
import time
import unittest
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
VARIANT_GO = (HERE / "internal" / "variant" / "variant.go").read_text()
VARIANTS = re.findall(r'^\t"([a-z-]+)",$', VARIANT_GO.split("var Variants = []string{")[1].split("}")[0], re.M)

TIMEOUT = 2.0  # loyalty's timeout, in seconds
REGION = "eu-west-1"
ACCOUNT = "000000000000"
BUS = "shop"
RUNTIME = "/2018-06-01/runtime"
YEAR = 365 * 24 * 3600

HAPPY_PATH = [
    {"op": "enroll", "customer": "a"},
    {"op": "enroll", "customer": "b"},
    {"op": "place", "id": "o1", "customer": "a", "total": 150, "parcels": ["p0", "p1"]},
    {"op": "place", "id": "o2", "customer": "b", "total": 50, "parcels": ["p0"]},
    {"op": "place", "id": "o3", "customer": "b", "total": 300,
     "parcels": ["p0", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9"]},
    {"op": "get_order", "id": "o1"},
    {"op": "put", "id": "c0", "order": "o1", "parcel": "p0"},
    {"op": "inbox", "messages": ["c0"]},
    {"op": "put", "id": "c1", "order": "o1", "parcel": "p1"},
    {"op": "inbox", "messages": ["c1"]},
    {"op": "get_order", "id": "o1"},
    {"op": "invoke", "event": "delivered/o1"},
    {"op": "get_customer", "customer": "a"},
    {"op": "get_award", "order": "o1"},
    {"op": "put", "id": "c2", "order": "o2", "parcel": "p0"},
    {"op": "inbox", "messages": ["c2"]},
    {"op": "refund", "id": "o1"},
    {"op": "invoke", "event": "refunded/o1"},
    {"op": "get_customer", "customer": "a"},
    {"op": "refund", "id": "o3"},
    {"op": "get_order", "id": "o2"},
    {"op": "get_customer", "customer": "b"},
    {"op": "get_award", "order": "o2"},
]

BIN: Path


def setUpModule() -> None:
    global BIN
    BIN = Path(tempfile.mkdtemp(prefix="loyalty-"))
    subprocess.run(["go", "build", "-o", f"{BIN}/", "./..."], cwd=HERE, check=True)


def tearDownModule() -> None:
    shutil.rmtree(BIN, ignore_errors=True)


class QuietServer(ThreadingHTTPServer):
    """A server whose connections may be cut when it is shut down."""

    daemon_threads = True

    def handle_error(self, request, client_address) -> None:
        pass


def read_body(handler: BaseHTTPRequestHandler) -> bytes:
    """A request's body, whole or chunked; aws-lambda-go sends results chunked, with trailers."""
    if handler.headers.get("Transfer-Encoding", "").lower() != "chunked":
        return handler.rfile.read(int(handler.headers.get("Content-Length", 0)))
    body = b""
    while True:
        size = int(handler.rfile.readline().split(b";")[0], 16)
        if size == 0:
            while handler.rfile.readline() not in (b"\r\n", b"\n", b""):
                pass  # trailers
            return body
        body += handler.rfile.read(size)
        handler.rfile.readline()


def reply(handler: BaseHTTPRequestHandler, status: int, body: dict, content_type: str) -> None:
    data = json.dumps(body).encode()
    handler.send_response(status)
    handler.send_header("Content-Type", content_type)
    handler.send_header("x-amzn-RequestId", str(uuid.uuid4()))
    handler.send_header("Content-Length", str(len(data)))
    handler.end_headers()
    handler.wfile.write(data)


class Environment:
    """One execution environment: a Runtime API server, and the function's process, which asks it for
    invocations."""

    def __init__(self, program: str, variant: str, env: dict[str, str]) -> None:
        self.cond = threading.Condition()
        self.waiting = False
        self.pending: tuple[str, bytes] | None = None
        self.results: dict[str, tuple[str, bytes]] = {}
        self.closed = False
        environment = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                if self.path != f"{RUNTIME}/invocation/next":
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                with environment.cond:
                    environment.waiting = True
                    environment.cond.notify_all()
                    environment.cond.wait_for(lambda: environment.pending or environment.closed)
                    if environment.closed:
                        self.close_connection = True
                        return
                    request_id, payload = environment.pending
                    environment.pending = None
                    environment.waiting = False
                self.send_response(200)
                self.send_header("Lambda-Runtime-Aws-Request-Id", request_id)
                self.send_header("Lambda-Runtime-Deadline-Ms", str(int((time.time() + TIMEOUT) * 1000)))
                self.send_header("Lambda-Runtime-Invoked-Function-Arn",
                                 f"arn:aws:lambda:{REGION}:{ACCOUNT}:function:{Path(program).name}")
                self.send_header("Lambda-Runtime-Trace-Id", "Root=1-00000000-000000000000000000000000")
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def do_POST(self) -> None:
                body = read_body(self)
                m = re.fullmatch(rf"{RUNTIME}/invocation/([^/]+)/(response|error)", self.path)
                if m:
                    with environment.cond:
                        environment.results[m[1]] = (m[2], body)
                        environment.cond.notify_all()
                self.send_response(202)
                self.send_header("Content-Length", "2")
                self.end_headers()
                self.wfile.write(b"{}")

            def log_message(self, *args) -> None:
                pass

        self.server = QuietServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.proc = subprocess.Popen(
            [program, "--variant", variant],
            env={
                "PATH": os.environ.get("PATH", ""),
                "AWS_LAMBDA_RUNTIME_API": f"127.0.0.1:{self.server.server_address[1]}",
                "AWS_LAMBDA_FUNCTION_NAME": Path(program).name,
                "AWS_REGION": REGION,
                **env,
            },
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        with self.cond:
            if not self.cond.wait_for(lambda: self.waiting or self.proc.poll() is not None, timeout=10):
                raise RuntimeError(f"{program} did not ask for an invocation")
            if not self.waiting:
                raise RuntimeError(f"{program} exited during initialisation")

    def invoke(self, payload: bytes) -> str:
        """How one invocation ended: "response", "error", "timeout" or "exit"."""
        request_id = str(uuid.uuid4())
        deadline = time.monotonic() + TIMEOUT
        with self.cond:
            self.pending = (request_id, payload)
            self.cond.notify_all()
            while request_id not in self.results:
                if self.proc.poll() is not None:
                    return "exit"
                left = deadline - time.monotonic()
                if left <= 0:
                    return "timeout"
                self.cond.wait(min(left, 0.05))
            return self.results.pop(request_id)[0]

    def close(self) -> None:
        with self.cond:
            self.closed = True
            self.cond.notify_all()
        self.proc.kill()
        self.proc.wait()
        self.server.shutdown()
        self.server.server_close()


class Function:
    """A function, with the environment that serves its next invocation."""

    def __init__(self, program: str, variant: str, env: dict[str, str]) -> None:
        self.args = (program, variant, env)
        self.environment = Environment(*self.args)

    def invoke(self, event: dict) -> bool:
        """Whether the invocation succeeded."""
        kind = self.environment.invoke(json.dumps(event).encode())
        if kind in ("timeout", "exit"):
            self.environment.close()
            self.environment = Environment(*self.args)
        return kind == "response"

    def close(self) -> None:
        self.environment.close()


def http(method: str, url: str, body: dict | None = None) -> dict:
    data = None if body is None else json.dumps(body).encode()
    req = Request(url, data=data, method=method, headers={"Content-Type": "application/json"})
    try:
        with urlopen(req, timeout=10) as resp:
            return {"status": resp.status, "body": json.loads(resp.read())}
    except HTTPError as e:
        return {"status": e.code, "body": json.loads(e.read())}


def listen(program: str, variant: str, env: dict[str, str] | None = None) -> tuple[subprocess.Popen, str]:
    proc = subprocess.Popen([program, "--port", "0", "--variant", variant], stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True,
                            env={"PATH": os.environ.get("PATH", ""), **(env or {})})
    line = proc.stdout.readline()
    port = re.fullmatch(r"listening on (\d+)\n", line)
    if not port:
        raise RuntimeError(f"{program} printed {line!r}")
    return proc, f"http://127.0.0.1:{port[1]}"


def wait_until_second_starts() -> None:
    """Keeps an invocation clear of the end of a second, so that loyalty reads the second it was given."""
    fraction = time.time() % 1
    if fraction > 0.8:
        time.sleep(1.01 - fraction)


class Infrastructure:
    """EventBridge and SQS, as SPEC.md describes them, for one case."""

    def __init__(self) -> None:
        self.cond = threading.Condition()
        self.bus: list[dict] = []  # every event accepted, in order
        self.ready: list[tuple[str, str]] = []  # (id, body) waiting for orders' next receive
        self.receipts: dict[str, str] = {}  # receipt handle -> carrier event id
        self.deleted: list[str] = []
        self.closed = False
        infra = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                params = json.loads(read_body(self) or b"{}")
                target = self.headers.get("X-Amz-Target", "")
                if target == "AWSEvents.PutEvents":
                    status, body = infra.put_events(params)
                    reply(self, status, body, "application/x-amz-json-1.1")
                elif target == "AmazonSQS.ReceiveMessage":
                    reply(self, 200, infra.receive(params), "application/x-amz-json-1.0")
                elif target == "AmazonSQS.DeleteMessage":
                    with infra.cond:
                        infra.deleted.append(infra.receipts[params["ReceiptHandle"]])
                        infra.cond.notify_all()
                    reply(self, 200, {}, "application/x-amz-json-1.0")
                else:
                    reply(self, 400, {"__type": "UnknownOperationException", "message": target},
                          "application/x-amz-json-1.0")

            def log_message(self, *args) -> None:
                pass

        self.server = QuietServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def put_events(self, params: dict) -> tuple[int, dict]:
        entries = params.get("Entries") or []
        if not 1 <= len(entries) <= 10:
            return 400, {"__type": "ValidationException",
                         "message": f"1 validation error detected: Value at 'entries' failed to satisfy "
                                    f"constraint: Member must have length less than or equal to 10"}
        out, failed = [], 0
        with self.cond:
            for e in entries:
                try:
                    detail = json.loads(e.get("Detail", ""))
                except ValueError:
                    detail = None
                if e.get("EventBusName", "default") != BUS or not e.get("Source") or not e.get("DetailType") \
                        or not isinstance(detail, dict):
                    failed += 1
                    out.append({"ErrorCode": "MalformedDetail", "ErrorMessage": "Detail is malformed."})
                    continue
                self.bus.append({"source": e["Source"], "detail-type": e["DetailType"], "detail": detail})
                out.append({"EventId": str(uuid.uuid4())})
            self.cond.notify_all()
        return 200, {"FailedEntryCount": failed, "Entries": out}

    def receive(self, params: dict) -> dict:
        wait = params.get("WaitTimeSeconds", 0)
        most = params.get("MaxNumberOfMessages", 1)
        with self.cond:
            self.cond.wait_for(lambda: self.ready or self.closed, timeout=wait)
            given, self.ready = self.ready[:most], self.ready[most:]
            messages = []
            for i, body in given:
                receipt = str(uuid.uuid4())
                self.receipts[receipt] = i
                messages.append({"MessageId": str(uuid.uuid5(uuid.NAMESPACE_URL, i)), "ReceiptHandle": receipt,
                                 "MD5OfBody": hashlib.md5(body.encode()).hexdigest(), "Body": body})
            self.cond.notify_all()
        return {"Messages": messages} if messages else {}

    def take_bus(self, start: int) -> list[dict]:
        with self.cond:
            return self.bus[start:]

    def close(self) -> None:
        with self.cond:
            self.closed = True
            self.cond.notify_all()
        self.server.shutdown()
        self.server.server_close()


class System:
    """The three services of one case, and the infrastructure between them."""

    def __init__(self, variant: str) -> None:
        self.infra = Infrastructure()
        self.ledger, self.ledger_url = listen(str(BIN / "ledger"), variant)
        self.orders, self.orders_url = listen(str(BIN / "orders"), variant, {
            "AWS_ENDPOINT_URL_EVENTBRIDGE": self.infra.url,
            "AWS_ENDPOINT_URL_SQS": self.infra.url,
            "AWS_REGION": REGION,
            "AWS_ACCESS_KEY_ID": "test",
            "AWS_SECRET_ACCESS_KEY": "test",
            "EVENT_BUS_NAME": BUS,
            "INBOX_QUEUE_URL": f"{self.infra.url}/{ACCOUNT}/orders-inbox",
        })
        self.loyalty = Function(str(BIN / "loyalty"), variant, {"LEDGER_URL": self.ledger_url})
        self.carrier: dict[str, str] = {}  # carrier event id -> the inbox message's body
        self.routed: dict[str, dict] = {}  # "delivered/<order>" -> orders' event
        self.offset = 0  # seconds the advance steps moved
        self.put_at: dict[str, int] = {}  # event -> offset when it was put
        self.times: dict[str, int] = {}  # event -> its `time`, once loyalty was first invoked with it
        self.award_times: dict[str, int] = {}  # order -> the `time` of the event its award came from

    def route(self, events: list[dict]) -> None:
        for e in events:
            kind = {"OrderDelivered": "delivered", "OrderRefunded": "refunded"}.get(e["detail-type"])
            if e["source"] == "shop.orders" and kind and e["detail"].get("total", 0) >= 100:
                key = f"{kind}/{e['detail']['order']}"
                self.routed[key] = e
                self.put_at[key] = self.offset

    def orders_request(self, method: str, path: str, body: dict | None = None) -> dict:
        start = len(self.infra.bus)
        result = http(method, self.orders_url + path, body)
        put = self.infra.take_bus(start)
        self.route(put)
        return {**result, "put": put}

    def run(self, step: dict) -> dict:
        op = step["op"]
        if op == "place":
            body = {k: step[k] for k in ("customer", "total", "parcels")}
            return self.orders_request("PUT", f"/orders/{step['id']}", body)
        if op == "get_order":
            return self.orders_request("GET", f"/orders/{step['id']}")
        if op == "refund":
            return self.orders_request("POST", f"/orders/{step['id']}/refund")
        if op == "put":
            self.carrier[step["id"]] = json.dumps({"order": step["order"], "parcel": step["parcel"]})
            return {"routed": step["id"]}
        if op == "inbox":
            return self.inbox(step["messages"])
        if op == "invoke":
            return {"succeeded": self.invoke(step["event"])}
        if op == "enroll":
            return http("PUT", f"{self.ledger_url}/customers/{step['customer']}")
        if op == "get_customer":
            return http("GET", f"{self.ledger_url}/customers/{step['customer']}")
        if op == "get_award":
            result = http("GET", f"{self.ledger_url}/entries/award-{step['order']}")
            body = result["body"]
            if result["status"] == 200 and "expires_at" in body:
                body["expires_in"] = body.pop("expires_at") - self.award_times[step["order"]]
            return result
        if op == "advance":
            self.offset += step["seconds"]
            return {}
        raise ValueError(op)

    def inbox(self, ids: list[str]) -> dict:
        start = len(self.infra.bus)
        with self.infra.cond:
            before = len(self.infra.deleted)
            self.infra.ready.extend((i, self.carrier[i]) for i in ids)
            self.infra.cond.notify_all()
            self.infra.cond.wait_for(lambda: len(self.infra.deleted) - before >= len(ids), timeout=2)
            deleted = self.infra.deleted[before:]
        time.sleep(0.05)
        put = self.infra.take_bus(start)
        self.route(put)
        return {"deleted": deleted, "put": put}

    def invoke(self, key: str) -> bool:
        e = self.routed[key]
        wait_until_second_starts()
        if key not in self.times:
            self.times[key] = int(time.time()) - (self.offset - self.put_at[key])
        at = self.times[key]
        if key.startswith("delivered/"):
            self.award_times.setdefault(key.split("/", 1)[1], at)
        envelope = {
            "version": "0",
            "id": str(uuid.uuid5(uuid.NAMESPACE_URL, key)),
            "detail-type": e["detail-type"],
            "source": e["source"],
            "account": ACCOUNT,
            "time": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(at)),
            "region": REGION,
            "resources": [],
            "detail": e["detail"],
        }
        return self.loyalty.invoke(envelope)

    def close(self) -> None:
        self.loyalty.close()
        for proc in (self.orders, self.ledger):
            proc.kill()
            proc.wait()
            proc.stdout.close()
        self.infra.close()


class Model:
    """SPEC.md, as the expected outcome of each step."""

    def __init__(self) -> None:
        self.orders: dict[str, dict] = {}
        self.arrived: set[tuple[str, str]] = set()
        self.carrier: dict[str, tuple[str, str]] = {}
        self.balances: dict[str, int] = {}
        self.awards: dict[str, dict] = {}
        self.revoked: set[str] = set()

    @staticmethod
    def event(detail_type: str, detail: dict) -> dict:
        return {"source": "shop.orders", "detail-type": detail_type, "detail": detail}

    def outcome(self, detail_type: str, order: str) -> dict:
        o = self.orders[order]
        return self.event(detail_type, {"order": order, "customer": o["customer"], "total": o["total"]})

    def run(self, step: dict) -> dict:
        op = step["op"]
        if op == "place":
            i = step["id"]
            if i in self.orders:
                return {"status": 409, "body": {"error": "exists"}, "put": []}
            self.orders[i] = {k: step[k] for k in ("customer", "total", "parcels")} | {"status": "dispatched"}
            put = [self.event("ParcelDispatched", {"order": i, "parcel": p}) for p in step["parcels"]]
            return {"status": 201, "body": {"id": i, "status": "dispatched"}, "put": put}
        if op == "get_order":
            i = step["id"]
            if i not in self.orders:
                return {"status": 404, "body": {"error": "not_found"}, "put": []}
            return {"status": 200, "body": {"id": i, "status": self.orders[i]["status"]}, "put": []}
        if op == "refund":
            i = step["id"]
            if i not in self.orders:
                return {"status": 404, "body": {"error": "not_found"}, "put": []}
            if self.orders[i]["status"] != "delivered":
                return {"status": 409, "body": {"error": "not_delivered"}, "put": []}
            self.orders[i]["status"] = "refunded"
            return {"status": 200, "body": {"id": i, "status": "refunded"},
                    "put": [self.outcome("OrderRefunded", i)]}
        if op == "put":
            self.carrier[step["id"]] = (step["order"], step["parcel"])
            return {"routed": step["id"]}
        if op == "inbox":
            put = []
            for i in step["messages"]:
                order, parcel = self.carrier[i]
                o = self.orders.get(order)
                if o is None or o["status"] != "dispatched" or parcel not in o["parcels"] \
                        or (order, parcel) in self.arrived:
                    continue
                self.arrived.add((order, parcel))
                if all((order, p) in self.arrived for p in o["parcels"]):
                    o["status"] = "delivered"
                    put.append(self.outcome("OrderDelivered", order))
            return {"deleted": list(step["messages"]), "put": put}
        if op == "invoke":
            kind, order = step["event"].split("/", 1)
            return {"succeeded": self.award(order) if kind == "delivered" else self.revoke(order)}
        if op == "enroll":
            c = step["customer"]
            self.balances.setdefault(c, 0)
            return {"status": 200, "body": {"customer": c, "balance": self.balances[c]}}
        if op == "get_customer":
            c = step["customer"]
            if c not in self.balances:
                return {"status": 404, "body": {"error": "not_found"}}
            return {"status": 200, "body": {"customer": c, "balance": self.balances[c]}}
        if op == "get_award":
            o = step["order"]
            if o not in self.awards:
                return {"status": 404, "body": {"error": "not_found"}}
            return {"status": 200, "body": self.awards[o]}
        if op == "advance":
            return {}
        raise ValueError(op)

    def award(self, order: str) -> bool:
        o = self.orders[order]
        if order in self.awards or order in self.revoked:
            return True
        if o["customer"] not in self.balances:
            return False
        self.balances[o["customer"]] += o["total"]
        self.awards[order] = {"id": f"award-{order}", "customer": o["customer"], "points": o["total"],
                              "expires_in": YEAR}
        return True

    def revoke(self, order: str) -> bool:
        o = self.orders[order]
        if order in self.revoked:
            return True
        if o["customer"] not in self.balances:
            return False
        if order in self.awards:
            self.balances[o["customer"]] -= o["total"]
        self.revoked.add(order)
        return True


def first_difference(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """The first step at which the variant and the model disagree: (step, expected, observed)."""
    system, model = System(variant), Model()
    try:
        for i, step in enumerate(case):
            expected, observed = model.run(step), system.run(step)
            if expected != observed:
                return i, expected, observed
        return None
    finally:
        system.close()


class LoyaltyEntry(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(sorted(MANIFEST["variants"]), sorted(VARIANTS))
        for name, v in BUGS.items():
            self.assertIn(v["service"], MANIFEST["services"], name)

    def test_correct_agrees_on_every_minimal_case(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(case=name):
                self.assertIsNone(first_difference("correct", bug["minimal_case"]))

    def test_correct_agrees_on_the_happy_path(self) -> None:
        self.assertIsNone(first_difference("correct", HAPPY_PATH))

    def test_each_bug_fails_as_expected(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                step, expected, observed = first_difference(name, bug["minimal_case"]) or (None, None, None)
                failure = bug["failure"]
                self.assertEqual(step, failure["step"])
                self.assertEqual(expected, failure["expected"])
                self.assertEqual(observed, failure["observed"])

    def test_each_bug_passes_the_happy_path(self) -> None:
        for name in BUGS:
            with self.subTest(variant=name):
                self.assertIsNone(first_difference(name, HAPPY_PATH))

    def test_unknown_variant_is_refused(self) -> None:
        for program in ("ledger", "orders"):
            result = subprocess.run([str(BIN / program), "--port", "0", "--variant", "nope"],
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0, program)


if __name__ == "__main__":
    unittest.main()
