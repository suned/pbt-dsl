"""Checks the fulfilment corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the outcome that expected.json records. Every bug variant must also
agree with the model on the happy path, where the queue behaves as a queue on a developer's machine
usually does.

SQS is a local HTTP server in this process that speaks the AWS JSON 1.0 protocol the SDK uses, for the
calls the service makes. It does not keep a queue of its own: each `deliver` step says what the service's
waiting ReceiveMessage gets, and each SendMessageBatch call is answered as the step's `sends` says. The
shipments queue drops a message whose deduplication id it has already accepted, as a FIFO queue does
within five minutes; a case runs in seconds.

Steps:

- `{"op": "stock", "sku": <sku>, "quantity": <n>}`, or with `"body"` in place of `"quantity"`;
  `{"op": "get_stock", "sku": <sku>}`; `{"op": "get_order", "order": <id>}`.
- `{"op": "send", "id": <id>, "body": <JSON>}`, or with `"text"` for a body that is not JSON: another
  service sends a message to the orders queue, to be delivered by a later step. Its outcome is
  `{"sent": <id>}`.
- `{"op": "deliver", "messages": [<message>, ...], "sends": [<answer>, ...]}`: the waiting ReceiveMessage
  gets these messages, in this order, each with a new receipt handle. A message is `{"id": <id>, "body":
  <JSON>}`, `{"id": <id>, "text": <text>}` for a body that is not JSON, or `{"id": <id>}` for a message
  sent or delivered before. An answer to a SendMessageBatch call is `ok`, `500`, `503`, `reset` (the connection is
  closed without applying), `applied-then-reset` (every entry is applied, then the connection is closed)
  or `fail:<ids>` (the entries with those ids, comma-separated, fail; the others are applied). Calls past
  the end of the list are answered `ok`.

  The outcome of a `deliver` step is what the queues saw once the service asked for messages again, or
  after SETTLE if it did not: `deleted`, the ids of the messages deleted, in order; `shipments`, the
  bodies the shipments queue accepted, in order; and `receiving`, whether the service asked again.
"""

import hashlib
import http.client
import json
import os
import re
import subprocess
import threading
import unittest
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
SERVER = (HERE / "server.js").read_text()
VARIANTS = re.findall(r'^  "([a-z-]+)",$', SERVER.split("export const VARIANTS = [")[1].split("];")[0], re.M)

ACCOUNT = "000000000000"
ORDERS = "orders"
SHIPMENTS = "shipments.fifo"
SETTLE = 3.0  # seconds to wait for the service to ask for messages again
WAIT = 20.0  # a ReceiveMessage's WaitTimeSeconds, after which it is answered with no messages

ORDER = re.compile(r"[A-Za-z0-9_-]{1,64}")
SKU = re.compile(r"[A-Za-z0-9_-]{1,32}")

HAPPY_PATH = [
    {"op": "stock", "sku": "a", "quantity": 5},
    {"op": "stock", "sku": "b", "quantity": 5},
    {"op": "deliver", "messages": [{"id": "m0", "body": {"type": "placed", "order": "o1", "lines": [
        {"sku": "a", "quantity": 2}, {"sku": "b", "quantity": 1}]}}]},
    {"op": "deliver", "messages": [{"id": "m1", "body": {"type": "placed", "order": "o2", "lines": [
        {"sku": "a", "quantity": 1}]}}]},
    {"op": "deliver", "messages": [{"id": "m2", "body": {"type": "placed", "order": "o3", "lines": [
        {"sku": "b", "quantity": 9}]}}]},
    {"op": "deliver", "messages": [{"id": "m3", "body": {"type": "cancelled", "order": "o1"}}]},
    {"op": "get_order", "order": "o1"},
    {"op": "get_order", "order": "o2"},
    {"op": "get_order", "order": "o3"},
    {"op": "get_stock", "sku": "a"},
    {"op": "get_stock", "sku": "b"},
]


def md5(text: str) -> str:
    return hashlib.md5(text.encode()).hexdigest()


def message_text(m: dict, bodies: dict[str, str]) -> str:
    """The body of a message in a `send` or `deliver` step, remembering it by id for a later delivery."""
    if "text" in m:
        bodies[m["id"]] = m["text"]
    elif "body" in m:
        bodies[m["id"]] = json.dumps(m["body"], separators=(",", ":"))
    return bodies[m["id"]]


class Sqs:
    """The two queues, answering each call as the current step says."""

    def __init__(self) -> None:
        self.cond = threading.Condition()
        self.closed = False
        self.receives = 0  # ReceiveMessage calls that have arrived
        self.waiting = False
        self.batch: list[tuple[str, str]] | None = None  # (id, body) for the waiting ReceiveMessage
        self.handles: dict[str, str] = {}  # receipt handle: message id
        self.answers: list[str] = []
        self.dedup: set[str] = set()
        self.deleted: list[str] = []
        self.shipments: list[dict] = []
        self.unexpected: list[str] = []
        sqs = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
                target = self.headers.get("X-Amz-Target", "")
                operation = target.removeprefix("AmazonSQS.")
                queue = body.get("QueueUrl", "").rsplit("/", 1)[-1]
                if operation == "ReceiveMessage" and queue == ORDERS:
                    self.reply(200, sqs.receive())
                elif operation == "DeleteMessageBatch" and queue == ORDERS:
                    self.reply(200, sqs.delete(body["Entries"]))
                elif operation == "SendMessageBatch" and queue == SHIPMENTS:
                    answer = sqs.send(body["Entries"])
                    if answer is None:
                        self.close_connection = True
                    else:
                        self.reply(*answer)
                else:
                    sqs.unexpected.append(f"{operation} on {queue}")
                    self.reply(400, error("InvalidAction", f"{operation} on {queue} is not expected"))

            def reply(self, status: int, answer: dict) -> None:
                text = json.dumps(answer).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/x-amz-json-1.0")
                self.send_header("x-amzn-RequestId", str(uuid.uuid4()))
                self.send_header("Content-Length", str(len(text)))
                self.end_headers()
                self.wfile.write(text)

            def log_message(self, *args) -> None:
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def url(self, queue: str) -> str:
        return f"http://127.0.0.1:{self.port}/{ACCOUNT}/{queue}"

    def receive(self) -> dict:
        with self.cond:
            self.receives += 1
            self.waiting = True
            self.cond.notify_all()
            self.cond.wait_for(lambda: self.batch is not None or self.closed, timeout=WAIT)
            batch, self.batch = self.batch or [], None
            self.waiting = False
            messages = []
            for message_id, text in batch:
                handle = f"{message_id}#{uuid.uuid4()}"
                self.handles[handle] = message_id
                messages.append({"MessageId": message_id, "ReceiptHandle": handle, "MD5OfBody": md5(text),
                                 "Body": text})
            return {"Messages": messages} if messages else {}

    def delete(self, entries: list[dict]) -> dict:
        with self.cond:
            for entry in entries:
                self.deleted.append(self.handles[entry["ReceiptHandle"]])
        return {"Successful": [{"Id": entry["Id"]} for entry in entries], "Failed": []}

    def send(self, entries: list[dict]) -> tuple[int, dict] | None:
        """The answer to a SendMessageBatch call, or None to close the connection without one."""
        for entry in entries:
            if not entry.get("MessageGroupId") or not entry.get("MessageDeduplicationId"):
                self.unexpected.append(f"entry {entry['Id']} without a group or deduplication id")
                return 400, error("MissingParameter", "a FIFO queue needs MessageGroupId and MessageDeduplicationId")
        with self.cond:
            answer = self.answers.pop(0) if self.answers else "ok"
        if answer in ("500", "503"):
            return int(answer), error("InternalError" if answer == "500" else "ServiceUnavailable", answer)
        if answer == "reset":
            return None
        failing = set(answer.removeprefix("fail:").split(",")) if answer.startswith("fail:") else set()
        successful = []
        for entry in entries:
            if entry["Id"] in failing:
                continue
            self.accept(entry)
            successful.append({"Id": entry["Id"], "MessageId": str(uuid.uuid4()),
                               "MD5OfMessageBody": md5(entry["MessageBody"]), "SequenceNumber": "1"})
        if answer == "applied-then-reset":
            return None
        failed = [{"Id": i, "SenderFault": False, "Code": "InternalError", "Message": "try again"}
                  for i in sorted(failing & {e["Id"] for e in entries})]
        return 200, {"Successful": successful, "Failed": failed}

    def accept(self, entry: dict) -> None:
        with self.cond:
            if entry["MessageDeduplicationId"] not in self.dedup:
                self.dedup.add(entry["MessageDeduplicationId"])
                self.shipments.append(json.loads(entry["MessageBody"]))

    def wait_until_receiving(self) -> bool:
        with self.cond:
            return self.cond.wait_for(lambda: self.waiting, timeout=SETTLE)

    def deliver(self, batch: list[tuple[str, str]], answers: list[str]) -> dict:
        with self.cond:
            if not self.cond.wait_for(lambda: self.waiting, timeout=SETTLE):
                return {"deleted": [], "shipments": [], "receiving": False}
            self.deleted, self.shipments, self.answers = [], [], list(answers)
            before = self.receives
            self.batch = batch
            self.cond.notify_all()
            receiving = self.cond.wait_for(lambda: self.receives > before, timeout=SETTLE)
            return {"deleted": self.deleted, "shipments": self.shipments, "receiving": receiving}

    def close(self) -> None:
        with self.cond:
            self.closed = True
            self.cond.notify_all()
        self.server.shutdown()
        self.server.server_close()


def error(code: str, message: str) -> dict:
    return {"__type": f"com.amazonaws.sqs#{code}", "message": message}


class Server:
    """The service under test, with its two queues."""

    def __init__(self, variant: str) -> None:
        self.sqs = Sqs()
        env = {k: v for k, v in os.environ.items() if not k.startswith("AWS_")}
        env.update({
            "AWS_ENDPOINT_URL_SQS": f"http://127.0.0.1:{self.sqs.port}",
            "AWS_REGION": "eu-west-1",
            "AWS_ACCESS_KEY_ID": "test",
            "AWS_SECRET_ACCESS_KEY": "test",
            "AWS_CONFIG_FILE": os.devnull,
            "AWS_SHARED_CREDENTIALS_FILE": os.devnull,
            "ORDERS_QUEUE_URL": self.sqs.url(ORDERS),
            "SHIPMENTS_QUEUE_URL": self.sqs.url(SHIPMENTS),
        })
        self.proc = subprocess.Popen(
            ["node", "server.js", "--port", "0", "--variant", variant],
            cwd=HERE, env=env, stdout=subprocess.PIPE, text=True,
        )
        line = self.proc.stdout.readline()
        if not line.startswith("listening on "):
            self.close()
            raise RuntimeError(f"unexpected first line from server: {line!r}")
        self.port = int(line.split()[-1])
        if not self.sqs.wait_until_receiving():
            self.close()
            raise RuntimeError("the service never asked for messages")
        self.bodies: dict[str, str] = {}

    def request(self, method: str, path: str, body: object = None) -> dict:
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            data = None if body is None else json.dumps(body)
            conn.request(method, path, body=data, headers={"Content-Type": "application/json"})
            resp = conn.getresponse()
            return {"status": resp.status, "body": json.loads(resp.read() or b"null")}
        finally:
            conn.close()

    def step(self, s: dict) -> dict:
        op = s["op"]
        if op == "stock":
            return self.request("PUT", f"/stock/{s['sku']}", s.get("body", {"quantity": s.get("quantity")}))
        if op == "get_stock":
            return self.request("GET", f"/stock/{s['sku']}")
        if op == "get_order":
            return self.request("GET", f"/orders/{s['order']}")
        if op == "send":
            message_text(s, self.bodies)
            return {"sent": s["id"]}
        if op == "deliver":
            batch = [(m["id"], message_text(m, self.bodies)) for m in s["messages"]]
            return self.sqs.deliver(batch, s.get("sends", []))
        raise ValueError(f"unknown op {op!r}")

    def close(self) -> None:
        self.proc.terminate()
        self.proc.wait(timeout=5)
        self.proc.stdout.close()
        self.sqs.close()


def is_count(v: object, low: int, high: int) -> bool:
    return isinstance(v, int) and not isinstance(v, bool) and low <= v <= high


def parse(text: str) -> dict | None:
    """The message a body holds, or None when it is not one SPEC.md describes."""
    try:
        m = json.loads(text)
    except ValueError:
        return None
    if not isinstance(m, dict) or not isinstance(m.get("order"), str) or not ORDER.fullmatch(m["order"]):
        return None
    if m.get("type") == "cancelled" and set(m) == {"type", "order"}:
        return m
    if m.get("type") != "placed" or set(m) != {"type", "order", "lines"}:
        return None
    lines = m["lines"]
    if not isinstance(lines, list) or not 1 <= len(lines) <= 10:
        return None
    skus = set()
    for line in lines:
        if not isinstance(line, dict) or set(line) != {"sku", "quantity"}:
            return None
        if not isinstance(line["sku"], str) or not SKU.fullmatch(line["sku"]) or line["sku"] in skus:
            return None
        if not is_count(line["quantity"], 1, 1000):
            return None
        skus.add(line["sku"])
    return m


class Model:
    """SPEC.md, as the outcome of each step."""

    def __init__(self) -> None:
        self.stock: dict[str, int] = {}
        self.orders: dict[str, dict] = {}  # by id: status, lines
        self.dedup: set[str] = set()
        self.bodies: dict[str, str] = {}

    def expect(self, s: dict) -> dict:
        op = s["op"]
        if op == "stock":
            body = s.get("body", {"quantity": s.get("quantity")})
            if not isinstance(body, dict) or set(body) != {"quantity"} or not is_count(body["quantity"], 0, 1000000):
                return outcome(400, {"error": "invalid_quantity"})
            self.stock[s["sku"]] = body["quantity"]
            return outcome(200, {"sku": s["sku"], "available": body["quantity"]})
        if op == "get_stock":
            return outcome(200, {"sku": s["sku"], "available": self.stock.get(s["sku"], 0)})
        if op == "get_order":
            if s["order"] not in self.orders:
                return outcome(404, {"error": "not_found"})
            return outcome(200, {"id": s["order"], "status": self.orders[s["order"]]["status"]})
        if op == "send":
            message_text(s, self.bodies)
            return {"sent": s["id"]}
        if op == "deliver":
            answers = list(s.get("sends", []))
            deleted, shipments = [], []
            for m in s["messages"]:
                if self.apply(parse(message_text(m, self.bodies)), answers, shipments):
                    deleted.append(m["id"])
            return {"deleted": deleted, "shipments": shipments, "receiving": True}
        raise ValueError(f"unknown op {op!r}")

    def apply(self, m: dict | None, answers: list[str], shipments: list[dict]) -> bool:
        if m is None:
            return True
        known = self.orders.get(m["order"])
        if m["type"] == "cancelled":
            if known is None:
                self.orders[m["order"]] = {"status": "cancelled", "lines": []}
            else:
                if known["status"] == "reserved":
                    for line in known["lines"]:
                        self.stock[line["sku"]] = self.stock.get(line["sku"], 0) + line["quantity"]
                known["status"] = "cancelled"
            return True
        if known is not None:
            return self.ship(m["order"], known["lines"], answers, shipments) if known["status"] == "reserved" else True
        if any(line["quantity"] > self.stock.get(line["sku"], 0) for line in m["lines"]):
            self.orders[m["order"]] = {"status": "rejected", "lines": m["lines"]}
            return True
        for line in m["lines"]:
            self.stock[line["sku"]] -= line["quantity"]
        self.orders[m["order"]] = {"status": "reserved", "lines": m["lines"]}
        return self.ship(m["order"], m["lines"], answers, shipments)

    def ship(self, order: str, lines: list[dict], answers: list[str], shipments: list[dict]) -> bool:
        pending = list(range(len(lines)))
        for _ in range(2):
            if not pending:
                break
            answer = answers.pop(0) if answers else "ok"
            if answer in ("500", "503", "reset"):
                continue
            failing = {int(i) for i in answer.removeprefix("fail:").split(",")} if answer.startswith("fail:") else set()
            for i in pending:
                if i not in failing and f"{order}:{i}" not in self.dedup:
                    self.dedup.add(f"{order}:{i}")
                    shipments.append({"order": order, **lines[i]})
            if answer != "applied-then-reset":
                pending = [i for i in pending if i in failing]
        return not pending


def outcome(status: int, body: dict | None) -> dict:
    return {"status": status, "body": body}


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None."""
    sut = Server(variant)
    model = Model()
    try:
        for i, s in enumerate(case):
            observed = sut.step(s)
            expected = model.expect(s)
            if observed != expected:
                return i, expected, observed
            if sut.sqs.unexpected:
                return i, {"unexpected": []}, {"unexpected": sut.sqs.unexpected}
        return None
    finally:
        sut.close()


class FulfilmentCorpusTest(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(set(MANIFEST["variants"]), set(VARIANTS))

    def test_correct_variant_agrees_with_model_on_every_minimal_case(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(case=name):
                self.assertIsNone(replay("correct", bug["minimal_case"]))

    def test_each_bug_variant_fails_as_expected(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                f = bug["failure"]
                result = replay(name, bug["minimal_case"])
                self.assertIsNotNone(result)
                step, expected, observed = result
                self.assertEqual(step, f["step"])
                self.assertEqual(expected, f["expected"])
                self.assertEqual(observed, f["observed"])

    def test_minimal_case_ends_at_the_failing_step(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                self.assertEqual(bug["failure"]["step"], len(bug["minimal_case"]) - 1)

    def test_each_bug_passes_the_happy_path(self) -> None:
        """Only behaviour beyond the happy path tells a bug variant from the correct one (SPEC.md)."""
        for name in VARIANTS:
            with self.subTest(variant=name):
                self.assertIsNone(replay(name, HAPPY_PATH))

    def test_paths_the_minimal_cases_do_not_cover(self) -> None:
        def placed(order: str, *lines: tuple[str, int]) -> dict:
            return {"type": "placed", "order": order, "lines": [{"sku": s, "quantity": q} for s, q in lines]}

        case = [
            {"op": "stock", "sku": "a", "quantity": -1},
            {"op": "stock", "sku": "a", "quantity": 1000001},
            {"op": "stock", "sku": "a", "body": {"quantity": True}},
            {"op": "stock", "sku": "a", "body": {"quantity": 1, "unit": "pcs"}},
            {"op": "stock", "sku": "a", "quantity": 3},
            {"op": "stock", "sku": "b", "quantity": 0},
            {"op": "get_order", "order": "missing"},
            {"op": "get_stock", "sku": "none"},
            # Invalid messages are deleted and change nothing; valid ones in the same batch are applied.
            {"op": "deliver", "messages": [
                {"id": "x0", "text": "not json"},
                {"id": "x1", "body": placed("x", ("a", True))},
                {"id": "x2", "body": placed("x", ("a", 1), ("a", 1))},
                {"id": "x3", "body": placed("x", *[(f"s{i}", 1) for i in range(11)])},
                {"id": "x4", "body": {**placed("x", ("a", 1)), "note": "hi"}},
                {"id": "x5", "body": {"type": "shipped", "order": "x"}},
                {"id": "x6", "body": placed("x", ("a", 1001))},
                {"id": "m0", "body": placed("o1", ("a", 2), ("b", 1))},
            ]},
            {"op": "get_order", "order": "x"},
            {"op": "get_order", "order": "o1"},
            # Faults: a message whose shipments were not all sent is kept, and its delivery again sends
            # the rest; the FIFO queue drops those already sent.
            {"op": "deliver", "messages": [{"id": "m1", "body": placed("o2", ("a", 1), ("c", 1))}]},
            {"op": "stock", "sku": "c", "quantity": 1},
            {"op": "deliver", "messages": [{"id": "m2", "body": placed("o3", ("a", 1), ("c", 1))}],
             "sends": ["fail:1", "503"]},
            {"op": "deliver", "messages": [{"id": "m2"}], "sends": ["reset", "ok"]},
            {"op": "stock", "sku": "d", "quantity": 1},
            {"op": "deliver", "messages": [{"id": "m3", "body": placed("o4", ("d", 1))}],
             "sends": ["applied-then-reset", "ok"]},
            {"op": "deliver", "messages": [{"id": "m3"}]},
            # A cancellation releases a reservation once; a rejected order is cancelled without stock.
            {"op": "deliver", "messages": [{"id": "m4", "body": {"type": "cancelled", "order": "o3"}},
                                           {"id": "m5", "body": {"type": "cancelled", "order": "o3"}},
                                           {"id": "m6", "body": {"type": "cancelled", "order": "o2"}}]},
            {"op": "get_order", "order": "o2"},
            {"op": "get_order", "order": "o3"},
            {"op": "get_stock", "sku": "a"},
            {"op": "get_stock", "sku": "c"},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(["node", "server.js", "--port", "0", "--variant", "bogus"], cwd=HERE,
                                capture_output=True)
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
