"""Checks the deposits corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the outcome that expected.json records. Every bug variant must also
agree with the model on the happy path, where the provider behaves as a sandbox usually does.

The server runs in this process. The payment provider is a local HTTP server that answers each call as the
step says (`provider`: one answer per call) and keeps the intents it has created, so that the invariant
"at most one intent for each deposit" can be checked after every step. Analytics is a local listener, or,
when the step says `"analytics": "refused"`, a port nothing listens on. Webhooks are sent by this check,
signed with the provider's secret, or with another one when the step says `"signature": "wrong"`; it checks
that each one is a delivery the provider's contract allows.

Steps:

- `{"op": "create", "amount": <n>, "provider": [<answer>, ...], "analytics": "ok" | "refused"}`, or with
  `"body"` in place of `"amount"` for a body that is not `{"amount": <n>}`. An answer is `accept` or
  `decline` (the provider's decision for a key it has not applied; for one it has, the first answer is
  replayed), `reset` (the connection is closed without applying), `applied-then-reset`
  (the intent is created, then the connection is closed), or `500`, `503`, `429`.
- `{"op": "get", "deposit": <d>}`, `{"op": "balance"}`.
- `{"op": "webhook", "deposit": <d>, "type": <event type>, "event": <event id>, "signature": "wrong"?}`.

A deposit `<d>` is an integer, the index of a deposit in the order they were created, or text, an id used
as it is.
"""

import hashlib
import hmac
import http.client
import json
import socket
import subprocess
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}

sys.path.insert(0, str(HERE))
import server  # noqa: E402

SECRET = b"whsec_test"
TIMESTAMP = "1700000000"
FINAL = {"payment_intent.succeeded": "succeeded", "payment_intent.payment_failed": "requires_payment_method"}
FAULTS = {"reset", "applied-then-reset", "500", "503", "429"}

HAPPY_PATH = [
    {"op": "create", "amount": 500},
    {"op": "create", "amount": 700},
    {"op": "webhook", "deposit": 0, "type": "payment_intent.processing", "event": "evt_1"},
    {"op": "webhook", "deposit": 1, "type": "payment_intent.processing", "event": "evt_2"},
    {"op": "webhook", "deposit": 0, "type": "payment_intent.succeeded", "event": "evt_3"},
    {"op": "webhook", "deposit": 1, "type": "payment_intent.succeeded", "event": "evt_4"},
    {"op": "get", "deposit": 0},
    {"op": "get", "deposit": 1},
    {"op": "balance"},
]


class Provider:
    """The payment provider, answering each call as the current step says."""

    def __init__(self) -> None:
        self.answers: list[str] = []
        self.applied: dict[str, tuple[int, dict]] = {}  # by idempotency key: the answer
        self.intents: dict[str, dict] = {}  # by id: amount, deposit, final event type or None
        self.events: dict[str, tuple[str, str]] = {}  # by event id: type, intent
        self.unexpected: list[str] = []
        provider = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)))
                answer = provider.answers.pop(0) if provider.answers else None
                if self.path != "/v1/payment_intents" or answer is None:
                    provider.unexpected.append(f"{self.path} with no answer left")
                    self.close_connection = True
                    return
                key = self.headers.get("Idempotency-Key")
                if answer in ("accept", "decline", "applied-then-reset") and key not in provider.applied:
                    provider.applied[key] = provider.apply(answer, body)
                if answer in FAULTS:
                    if answer in ("reset", "applied-then-reset"):
                        self.close_connection = True
                        return
                    self.send(int(answer), {"error": {"type": "api_error"}})
                    return
                self.send(*provider.applied[key])

            def send(self, status: int, data: dict) -> None:
                raw = json.dumps(data).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, format: str, *args: object) -> None:
                pass

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.http.serve_forever, args=(0.01,), daemon=True)
        self.thread.start()

    def apply(self, answer: str, body: dict) -> tuple[int, dict]:
        if answer == "decline":
            return 402, {"error": {"type": "card_error", "code": "card_declined"}}
        intent = f"pi_{len(self.intents) + 1:05d}"
        self.intents[intent] = {"amount": body["amount"], "deposit": body["metadata"]["deposit"], "final": None}
        return 200, {"id": intent, **body, "status": "processing"}

    def intents_for(self, deposit: str) -> list[str]:
        return [i for i, v in self.intents.items() if v["deposit"] == deposit]

    def event(self, deposit: str, kind: str, event: str) -> bytes:
        """The body of an event the contract allows the provider to deliver now."""
        intents = self.intents_for(deposit)
        if len(intents) != 1:
            raise AssertionError(f"no single intent for {deposit} to send {kind} for")
        intent = intents[0]
        if self.events.setdefault(event, (kind, intent)) != (kind, intent):
            raise AssertionError(f"event id {event} reused for another event")
        state = self.intents[intent]
        if kind in FINAL:
            if state["final"] not in (None, kind):
                raise AssertionError(f"{intent} cannot both {state['final']} and {kind}")
            state["final"] = kind
        status = FINAL.get(kind, "processing")
        obj = {"id": intent, "amount": state["amount"], "currency": "dkk", "status": status,
               "metadata": {"deposit": deposit}}
        return json.dumps({"id": event, "type": kind, "data": {"object": obj}}).encode()

    def close(self) -> None:
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)


class Analytics:
    """A listener that answers every request `200`."""

    def __init__(self) -> None:
        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                self.rfile.read(int(self.headers.get("Content-Length") or 0))
                self.send_response(200)
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, format: str, *args: object) -> None:
                pass

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.http.serve_forever, args=(0.01,), daemon=True)
        self.thread.start()

    def close(self) -> None:
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)


def closed_port() -> tuple[str, int]:
    """An address nothing listens on, so a connection to it is refused."""
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()


class Server:
    """The service in this process, on a free port, with the provider and analytics beside it."""

    def __init__(self, variant: str) -> None:
        self.provider, self.analytics = Provider(), Analytics()
        self.ids: list[str] = []  # deposit ids, in the order they were created
        self.saved = (server.PROVIDER, server.SECRET, server.ANALYTICS)
        server.VARIANT = variant
        server.PROVIDER = self.provider.http.server_address
        server.SECRET = SECRET
        server.reset()
        self.http = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        self.port = self.http.server_address[1]
        self.thread = threading.Thread(target=self.http.serve_forever, args=(0.01,), daemon=True)
        self.thread.start()

    def deposit(self, d: int | str) -> str:
        return self.ids[d] if isinstance(d, int) else d

    def step(self, s: dict) -> dict:
        op, headers, body = s["op"], {}, None
        server.ANALYTICS = closed_port() if s.get("analytics") == "refused" else self.analytics.http.server_address
        if op == "create":
            self.provider.answers = list(s.get("provider", ["accept"]))
            method, path = "POST", "/deposits"
            body = json.dumps(s["body"] if "body" in s else {"amount": s["amount"]}).encode()
        elif op == "get":
            method, path = "GET", f"/deposits/{self.deposit(s['deposit'])}"
        elif op == "balance":
            method, path = "GET", "/balance"
        elif op == "webhook":
            method, path = "POST", "/webhooks/provider"
            deposit = self.deposit(s["deposit"])
            wrong = s.get("signature") == "wrong"
            body = forged(deposit, s["type"], s["event"]) if wrong else self.provider.event(
                deposit, s["type"], s["event"])
            key = b"whsec_other" if wrong else SECRET
            mac = hmac.new(key, TIMESTAMP.encode() + b"." + body, hashlib.sha256).hexdigest()
            headers["Provider-Signature"] = f"t={TIMESTAMP},v1={mac}"
        else:
            raise ValueError(f"unknown op {op!r}")
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            conn.request(method, path, body=body, headers=headers)
            resp = conn.getresponse()
            status, raw = resp.status, resp.read()
        finally:
            conn.close()
        data = json.loads(raw) if raw else None
        if op == "create" and isinstance(data, dict) and isinstance(data.get("id"), str):
            if data["id"] in self.ids:
                raise AssertionError(f"deposit id {data['id']} returned twice")
            self.ids.append(data["id"])
            data = {**data, "id": "new"}
        if self.provider.unexpected:
            raise AssertionError(f"unexpected calls to the provider: {self.provider.unexpected}")
        return {"status": status, "body": data}

    def intents(self) -> int:
        """The most payment intents the provider holds for one deposit."""
        return max((len(self.provider.intents_for(d)) for d in self.ids), default=0)

    def close(self) -> None:
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)
        self.provider.close()
        self.analytics.close()
        server.PROVIDER, server.SECRET, server.ANALYTICS = self.saved
        server.VARIANT = "correct"


def forged(deposit: str, kind: str, event: str) -> bytes:
    obj = {"id": "pi_forged", "amount": 1, "currency": "dkk", "status": FINAL.get(kind, "processing"),
           "metadata": {"deposit": deposit}}
    return json.dumps({"id": event, "type": kind, "data": {"object": obj}}).encode()


class Model:
    """The state SPEC.md describes, and the response it requires for each step."""

    def __init__(self, sut: Server) -> None:
        self.sut = sut
        self.deposits: list[dict] = []  # amount, status, in the order they were created
        self.balance = 0

    def deposit(self, d: int | str) -> dict | None:
        if isinstance(d, int):
            return self.deposits[d]
        ids = self.sut.ids
        return self.deposits[ids.index(d)] if d in ids else None

    def expect(self, s: dict) -> dict:
        op = s["op"]
        if op == "create":
            amount = s["body"].get("amount") if "body" in s else s["amount"]
            if ("body" in s and set(s["body"]) != {"amount"}) or type(amount) is not int or not (
                1 <= amount <= server.MAX_AMOUNT
            ):
                return outcome(400, {"error": "invalid_amount"})
            decision = provider_decision(s.get("provider", ["accept"]))
            status = {"accept": "pending", "decline": "failed", None: "pending"}[decision]
            self.deposits.append({"amount": amount, "status": status})
            return outcome(202 if decision is None else 201, {"id": "new", "amount": amount, "status": status})
        if op == "get":
            d = self.deposit(s["deposit"])
            if d is None:
                return outcome(404, {"error": "not_found"})
            return outcome(200, {"id": self.sut.deposit(s["deposit"]), **d})
        if op == "balance":
            return outcome(200, {"balance": self.balance})
        if op == "webhook":
            if s.get("signature") == "wrong":
                return outcome(400, {"error": "invalid_signature"})
            d = self.deposit(s["deposit"])
            if d is not None and d["status"] == "pending":
                if s["type"] == "payment_intent.succeeded":
                    d["status"] = "succeeded"
                    self.balance += d["amount"]
                elif s["type"] == "payment_intent.payment_failed":
                    d["status"] = "failed"
            return outcome(204, None)
        raise ValueError(f"unknown op {op!r}")


def provider_decision(answers: list[str]) -> str | None:
    """What the service learns from the provider under SPEC.md's retry: `accept`, `decline`, or None when
    both calls fail. An intent applied before a fault is accepted, and a later call replays it."""
    applied = None
    for answer in answers[:2]:
        if answer in ("accept", "decline"):
            return applied or answer
        if answer == "applied-then-reset":
            applied = applied or "accept"
    return None


def outcome(status: int, body: dict | None) -> dict:
    return {"status": status, "body": body}


INVARIANT = {"intents_per_deposit": {"at_most": 1}}


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None. After every
    step, the provider must hold at most one intent for each deposit."""
    sut = Server(variant)
    model = Model(sut)
    try:
        for i, s in enumerate(case):
            observed = sut.step(s)
            expected = model.expect(s)
            if observed != expected:
                return i, expected, observed
            if sut.intents() > 1:
                return i, INVARIANT, {"intents_per_deposit": sut.intents()}
        return None
    finally:
        sut.close()


class DepositsCorpusTest(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(set(MANIFEST["variants"]), set(server.VARIANTS))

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
        for name in server.VARIANTS:
            with self.subTest(variant=name):
                self.assertIsNone(replay(name, HAPPY_PATH))

    def test_paths_the_minimal_cases_do_not_cover(self) -> None:
        case = [
            {"op": "create", "amount": 0},
            {"op": "create", "amount": server.MAX_AMOUNT + 1},
            {"op": "create", "body": {"amount": True}},
            {"op": "create", "body": {"amount": 1, "currency": "dkk"}},
            {"op": "create", "body": {}},
            {"op": "get", "deposit": "dep_missing"},
            {"op": "create", "amount": server.MAX_AMOUNT, "provider": ["503", "decline"]},
            {"op": "create", "amount": 3, "provider": ["reset", "429"]},
            {"op": "create", "amount": 4, "provider": ["applied-then-reset", "500"]},
            {"op": "create", "amount": 5, "provider": ["decline"], "analytics": "refused"},
            {"op": "webhook", "deposit": 2, "type": "payment_intent.processing", "event": "evt_a"},
            {"op": "webhook", "deposit": 2, "type": "payment_intent.payment_failed", "event": "evt_b"},
            {"op": "webhook", "deposit": 2, "type": "payment_intent.payment_failed", "event": "evt_b"},
            {"op": "webhook", "deposit": "dep_missing", "type": "payment_intent.succeeded", "event": "evt_c",
             "signature": "wrong"},
            {"op": "get", "deposit": 0},
            {"op": "get", "deposit": 1},
            {"op": "get", "deposit": 2},
            {"op": "get", "deposit": 3},
            {"op": "balance"},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus", "--provider-secret", "s"],
            cwd=HERE, capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
