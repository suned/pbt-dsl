"""Checks the referrals corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against fresh services and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the outcome that expected.json records. Every bug in the events
function must also agree with the model on the happy path, where each message is delivered once, alone,
to an environment that lives for the whole case.

The Lambda platform is played by this file: for each execution environment, a Runtime API server and the
function's process, which asks it for invocations as it would ask Lambda. A function URL request is turned
into a payload format 2.0 event, header names in lower case, and the function's result into a response as
a function URL does. A delivery is an SQS event with the step's messages; the messages the poller deletes
are those the result does not report as failures, and none when it fails, times out or names a failure by
anything but a message id of the batch. A timed-out invocation's environment is stopped, and the next
invocation starts a new one. The functions are built for the host with `go build`.

Steps:

- `{"op": "open_account", "user": <user>}`, `{"op": "get_account", "user": <user>}`: requests to bank.
- `{"op": "get_referral", "user": <user>, "viewer": <user>}`: `GET /referrals/<user>` through api's
  function URL, with `X-User: <viewer>`.
- `{"op": "send", "id": <id>, "body": <JSON>}`, or with `"text"` for a body that is not JSON: another
  service sends a message to the events queue, to be delivered by a later step. Its outcome is
  `{"sent": <id>}`.
- `{"op": "deliver", "messages": [<id>, ...]}`: the events function is invoked with these messages, in
  this order, each with a new receipt handle. Its outcome is `{"deleted": [<id>, ...]}`.

`get_referral` and `deliver` take `"cold_start": true` to stop the function's environment and start a new
one before the invocation.
"""

import base64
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
from urllib.request import Request, urlopen
from urllib.error import HTTPError

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
VARIANT_GO = (HERE / "internal" / "variant" / "variant.go").read_text()
VARIANTS = re.findall(r'^\t"([a-z-]+)",$', VARIANT_GO.split("var Variants = []string{")[1].split("}")[0], re.M)

TIMEOUT = 2.0  # the events function's timeout, in seconds
REGION = "eu-west-1"
QUEUE_ARN = f"arn:aws:sqs:{REGION}:000000000000:events"
USER = re.compile(r"[A-Za-z0-9_-]{1,32}")
RUNTIME = "/2018-06-01/runtime"

# Bugs in the function URL's translation, which every request goes through: a unit test that writes the
# event by hand passes them, so the happy path below cannot tell them apart from the correct variant.
URL_BUGS = {"header-case", "status-inferred"}

HAPPY_PATH = [
    {"op": "open_account", "user": "a"},
    {"op": "open_account", "user": "b"},
    {"op": "open_account", "user": "c"},
    {"op": "send", "id": "m0", "body": {"type": "signed_up", "user": "a", "ref": "b"}},
    {"op": "deliver", "messages": ["m0"]},
    {"op": "send", "id": "m1", "body": {"type": "order_filled", "user": "a"}},
    {"op": "deliver", "messages": ["m1"]},
    {"op": "send", "id": "m2", "body": {"type": "signed_up", "user": "c", "ref": "a"}},
    {"op": "deliver", "messages": ["m2"]},
    {"op": "send", "id": "m3", "body": {"type": "signed_up", "user": "a", "ref": "c"}},
    {"op": "deliver", "messages": ["m3"]},
    {"op": "send", "id": "m4", "body": {"type": "order_filled", "user": "c"}},
    {"op": "deliver", "messages": ["m4"]},
    {"op": "send", "id": "m5", "body": {"type": "order_filled", "user": "b"}},
    {"op": "deliver", "messages": ["m5"]},
    {"op": "get_account", "user": "a"},
    {"op": "get_account", "user": "b"},
    {"op": "get_account", "user": "c"},
    {"op": "get_referral", "user": "a", "viewer": "a"},
    {"op": "get_referral", "user": "c", "viewer": "c"},
]

BIN: Path


def setUpModule() -> None:
    global BIN
    BIN = Path(tempfile.mkdtemp(prefix="referrals-"))
    subprocess.run(["go", "build", "-o", f"{BIN}/", "./..."], cwd=HERE, check=True)


def tearDownModule() -> None:
    shutil.rmtree(BIN, ignore_errors=True)


class QuietServer(ThreadingHTTPServer):
    """A server whose connections may be cut when an environment is stopped."""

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


class Environment:
    """One execution environment: a Runtime API server, and the function's process, which asks it for
    invocations."""

    def __init__(self, program: str, variant: str, env: dict[str, str]) -> None:
        self.cond = threading.Condition()
        self.waiting = False  # the process is waiting in GET next
        self.pending: tuple[str, bytes] | None = None
        self.results: dict[str, tuple[str, bytes]] = {}
        self.closed = False
        environment = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                if self.path != f"{RUNTIME}/invocation/next":
                    self.reply(404, b"{}")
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
                                 f"arn:aws:lambda:{REGION}:000000000000:function:{Path(program).name}")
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
                self.reply(202, b"{}")

            def reply(self, status: int, body: bytes) -> None:
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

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

    def invoke(self, payload: bytes, timeout: float) -> tuple[str, bytes]:
        """The result of one invocation: ("response" | "error", body), ("timeout", b"") or ("exit", b"")."""
        request_id = str(uuid.uuid4())
        deadline = time.monotonic() + timeout
        with self.cond:
            self.pending = (request_id, payload)
            self.cond.notify_all()
            while request_id not in self.results:
                if self.proc.poll() is not None:
                    return "exit", b""
                left = deadline - time.monotonic()
                if left <= 0:
                    return "timeout", b""
                self.cond.wait(min(left, 0.05))
            return self.results.pop(request_id)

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

    def invoke(self, event: dict, cold_start: bool = False) -> tuple[str, bytes]:
        if cold_start:
            self.restart()
        kind, body = self.environment.invoke(json.dumps(event).encode(), TIMEOUT)
        if kind in ("timeout", "exit"):
            self.restart()
        return kind, body

    def restart(self) -> None:
        self.environment.close()
        self.environment = Environment(*self.args)

    def close(self) -> None:
        self.environment.close()


def url_event(method: str, path: str, headers: dict[str, str]) -> dict:
    now = time.time()
    return {
        "version": "2.0",
        "routeKey": "$default",
        "rawPath": path,
        "rawQueryString": "",
        "headers": {k.lower(): v for k, v in headers.items()},
        "requestContext": {
            "accountId": "anonymous",
            "apiId": "referrals",
            "domainName": f"referrals.lambda-url.{REGION}.on.aws",
            "domainPrefix": "referrals",
            "http": {"method": method, "path": path, "protocol": "HTTP/1.1", "sourceIp": "127.0.0.1",
                     "userAgent": "test_variants"},
            "requestId": str(uuid.uuid4()),
            "routeKey": "$default",
            "stage": "$default",
            "time": time.strftime("%d/%b/%Y:%H:%M:%S +0000", time.gmtime(now)),
            "timeEpoch": int(now * 1000),
        },
        "isBase64Encoded": False,
    }


def url_response(kind: str, body: bytes) -> dict:
    """What a function URL answers for an invocation's result."""
    if kind != "response":
        return {"status": 502}
    result = json.loads(body)
    if not isinstance(result, dict) or "statusCode" not in result:
        return {"status": 200, "body": result}
    text = result.get("body") or ""
    if result.get("isBase64Encoded"):
        text = base64.b64decode(text).decode()
    return {"status": result["statusCode"], "body": json.loads(text) if text else None}


def http(method: str, url: str) -> dict:
    try:
        with urlopen(Request(url, method=method), timeout=5) as resp:
            return {"status": resp.status, "body": json.loads(resp.read())}
    except HTTPError as e:
        return {"status": e.code, "body": json.loads(e.read())}


def listen(program: str, variant: str) -> tuple[subprocess.Popen, str]:
    proc = subprocess.Popen([program, "--port", "0", "--variant", variant], stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, text=True)
    line = proc.stdout.readline()
    port = re.fullmatch(r"listening on (\d+)\n", line)
    if not port:
        raise RuntimeError(f"{program} printed {line!r}")
    return proc, f"http://127.0.0.1:{port[1]}"


class System:
    """The four services of one case, and the events queue's messages."""

    def __init__(self, variant: str) -> None:
        self.store, store_url = listen(str(BIN / "store"), variant)
        self.bank, self.bank_url = listen(str(BIN / "bank"), variant)
        env = {"STORE_URL": store_url, "BANK_URL": self.bank_url}
        self.api = Function(str(BIN / "api"), variant, env)
        self.events = Function(str(BIN / "events"), variant, env)
        self.bodies: dict[str, str] = {}
        self.message_ids: dict[str, str] = {}
        self.receives: dict[str, int] = {}

    def run(self, step: dict) -> dict:
        op = step["op"]
        if op == "open_account":
            return http("PUT", f"{self.bank_url}/accounts/{step['user']}")
        if op == "get_account":
            return http("GET", f"{self.bank_url}/accounts/{step['user']}")
        if op == "get_referral":
            event = url_event("GET", f"/referrals/{step['user']}", {"X-User": step["viewer"]})
            return url_response(*self.api.invoke(event, step.get("cold_start", False)))
        if op == "send":
            self.bodies[step["id"]] = step["text"] if "text" in step else json.dumps(step["body"])
            self.message_ids[step["id"]] = str(uuid.uuid4())
            return {"sent": step["id"]}
        if op == "deliver":
            return {"deleted": self.deliver(step["messages"], step.get("cold_start", False))}
        raise ValueError(op)

    def deliver(self, ids: list[str], cold_start: bool) -> list[str]:
        records = []
        for i in ids:
            self.receives[i] = self.receives.get(i, 0) + 1
            records.append({
                "messageId": self.message_ids[i],
                "receiptHandle": base64.b64encode(os.urandom(24)).decode(),
                "body": self.bodies[i],
                "attributes": {"ApproximateReceiveCount": str(self.receives[i]),
                               "SentTimestamp": str(int(time.time() * 1000)), "SenderId": "000000000000",
                               "ApproximateFirstReceiveTimestamp": str(int(time.time() * 1000))},
                "messageAttributes": {},
                "md5OfBody": "",
                "eventSource": "aws:sqs",
                "eventSourceARN": QUEUE_ARN,
                "awsRegion": REGION,
            })
        kind, body = self.events.invoke({"Records": records}, cold_start)
        if kind != "response":
            return []
        result = json.loads(body)
        failures = result.get("batchItemFailures") if isinstance(result, dict) else None
        if not failures:
            return list(ids)
        batch = {self.message_ids[i] for i in ids}
        named = [f.get("itemIdentifier") if isinstance(f, dict) else None for f in failures]
        if any(n not in batch for n in named):
            return []  # a failure named by anything but a message id of the batch fails the batch
        return [i for i in ids if self.message_ids[i] not in named]

    def close(self) -> None:
        self.api.close()
        self.events.close()
        for proc in (self.store, self.bank):
            proc.kill()
            proc.wait()


class Model:
    """SPEC.md, as the expected outcome of each step."""

    def __init__(self) -> None:
        self.balances: dict[str, int] = {}
        self.referrals: dict[str, dict] = {}
        self.bodies: dict[str, str] = {}

    def run(self, step: dict) -> dict:
        op = step["op"]
        if op == "open_account":
            self.balances.setdefault(step["user"], 0)
            return {"status": 200, "body": {"user": step["user"], "balance": self.balances[step["user"]]}}
        if op == "get_account":
            if step["user"] not in self.balances:
                return {"status": 404, "body": {"error": "not_found"}}
            return {"status": 200, "body": {"user": step["user"], "balance": self.balances[step["user"]]}}
        if op == "get_referral":
            if step["viewer"] != step["user"]:
                return {"status": 403, "body": {"error": "forbidden"}}
            if step["user"] not in self.referrals:
                return {"status": 404, "body": {"error": "not_found"}}
            return {"status": 200, "body": self.referrals[step["user"]]}
        if op == "send":
            self.bodies[step["id"]] = step["text"] if "text" in step else json.dumps(step["body"])
            return {"sent": step["id"]}
        if op == "deliver":
            return {"deleted": [i for i in step["messages"] if self.apply(self.bodies[i])]}
        raise ValueError(op)

    @staticmethod
    def parse(text: str) -> dict | None:
        try:
            m = json.loads(text)
        except ValueError:
            return None
        if not isinstance(m, dict) or not isinstance(m.get("user"), str) or not USER.fullmatch(m["user"]):
            return None
        if m.get("type") == "signed_up" and set(m) == {"type", "user", "ref"}:
            ref = m["ref"]
            return m if ref is None or (isinstance(ref, str) and USER.fullmatch(ref)) else None
        if m.get("type") == "order_filled" and set(m) == {"type", "user"}:
            return m
        return None

    def apply(self, text: str) -> bool:
        """Applies a delivered message; whether the poller deletes it."""
        m = self.parse(text)
        if m is None:
            return True
        user = m["user"]
        if m["type"] == "signed_up":
            if m["ref"] not in (None, user) and user not in self.referrals:
                self.referrals[user] = {"user": user, "sharer": m["ref"], "reward": "awaiting_first_trade",
                                        "sharer_reward": "awaiting_first_trade"}
            return True
        r = self.referrals.get(user)
        if r is None:
            return True
        for leg, payee, amount in (("reward", user, 100), ("sharer_reward", r["sharer"], 50)):
            if r[leg] == "granted":
                continue
            if payee not in self.balances:
                return False
            self.balances[payee] += amount
            r[leg] = "granted"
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


class ReferralsEntry(unittest.TestCase):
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

    def test_each_events_bug_passes_the_happy_path(self) -> None:
        for name in BUGS.keys() - URL_BUGS:
            with self.subTest(variant=name):
                self.assertIsNone(first_difference(name, HAPPY_PATH))

    def test_unknown_variant_is_refused(self) -> None:
        for program in ("store", "bank"):
            result = subprocess.run([str(BIN / program), "--port", "0", "--variant", "nope"],
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0, program)


if __name__ == "__main__":
    unittest.main()
