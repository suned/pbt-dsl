"""Checks the orders corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the response that expected.json records.

Steps name orders by the `create` step that created them (SPEC.md), so the model learns each order's id
from the server's answer to that `create`. A `create`'s expected id is "new": any id not returned before.
A `create` step sends its `body` as JSON, or its `raw` text as it is, for bodies that are not valid JSON.
"""

import http.client
import json
import re
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}

sys.path.insert(0, str(HERE))
import server  # noqa: E402

INVALID = {"status": 400, "body": {"error": "invalid_request"}}
NOT_FOUND = {"status": 404, "body": {"error": "not_found"}}


def is_text(v: object, shortest: int, longest: int) -> bool:
    if not isinstance(v, str) or any(0xD800 <= ord(c) <= 0xDFFF for c in v):
        return False
    return shortest <= len(v) <= longest


def is_integer(v: object, lowest: int, highest: int) -> bool:
    return type(v) is int and lowest <= v <= highest


def is_object(v: object, required: set[str], optional: set[str] = set()) -> bool:
    return isinstance(v, dict) and required <= v.keys() <= required | optional


def is_order(o: object) -> bool:
    """Whether `o` is an order as SPEC.md describes it."""
    if not is_object(o, {"customer", "items", "shipping"}, {"address", "note"}):
        return False
    c = o["customer"]
    if not is_object(c, {"name", "email"}) or not is_text(c["name"], 1, 50):
        return False
    email = r"[^@ \t\r\n]{1,64}@[^@ \t\r\n]{1,35}"
    if not is_text(c["email"], 1, 100) or not re.fullmatch(email, c["email"]):
        return False
    items = o["items"]
    if not isinstance(items, list) or not 1 <= len(items) <= 10:
        return False
    for i in items:
        if not is_object(i, {"sku", "quantity", "unit_price"}):
            return False
        if not is_text(i["sku"], 7, 7) or not re.fullmatch(r"[A-Z]{3}-[0-9]{3}", i["sku"]):
            return False
        if not is_integer(i["quantity"], 1, 99) or not is_integer(i["unit_price"], 0, 100000):
            return False
    if len({i["sku"] for i in items}) != len(items):
        return False
    if o["shipping"] not in ("pickup", "standard", "express"):
        return False
    if (o["shipping"] == "pickup") == ("address" in o):
        return False
    if "address" in o:
        a = o["address"]
        if not is_object(a, {"line", "country"}) or not is_text(a["line"], 1, 100):
            return False
        if a["country"] not in ("DK", "DE", "NO", "SE"):
            return False
    return "note" not in o or is_text(o["note"], 0, 200)


class Model:
    """The state SPEC.md describes, and the response it requires for each step."""

    def __init__(self) -> None:
        self.ids: list[int] = []  # the id of each created order, by `create` step
        self.orders: dict[int, dict] = {}  # by id, in the order they were created

    def id(self, ref: int) -> int:
        return self.ids[ref - 1]

    def summary(self, id: int) -> dict:
        o = self.orders[id]
        return {"id": id, "status": o["status"], "total": o["total"]}

    def expect(self, s: dict) -> dict:
        op = s["op"]
        if op == "create":
            if "raw" in s or not is_order(s["body"]):
                return INVALID
            total = sum(i["quantity"] * i["unit_price"] for i in s["body"]["items"])
            return {"status": 201, "body": {"id": "new", "status": "open", "total": total}}
        if op == "list":
            return {"status": 200, "body": {"orders": [self.summary(id) for id in self.orders]}}
        if op in ("get", "cancel"):
            id = self.id(s["order"])
            if id not in self.orders:
                return NOT_FOUND
            if op == "get":
                return {"status": 200, "body": {**self.orders[id]["order"], **self.summary(id)}}
            if self.orders[id]["status"] == "cancelled":
                return {"status": 409, "body": {"error": "already_cancelled"}}
            self.orders[id]["status"] = "cancelled"
            return {"status": 200, "body": {"id": id, "status": "cancelled"}}
        if op == "request":
            return NOT_FOUND
        raise ValueError(f"unknown op {op!r}")

    def agrees(self, s: dict, expected: dict, observed: dict) -> bool:
        """Whether `observed` is a response SPEC.md allows, and if so, updates the model with it."""
        if s["op"] != "create" or expected["status"] != 201:
            return expected == observed
        body = observed["body"]
        id = body.get("id") if isinstance(body, dict) else None
        if type(id) is not int or id <= 0 or id in self.orders:
            return False
        if observed != {"status": 201, "body": {**expected["body"], "id": id}}:
            return False
        self.ids.append(id)
        self.orders[id] = {"order": s["body"], "status": "open", "total": body["total"]}
        return True


class Server:
    def __init__(self, variant: str) -> None:
        argv = [sys.executable, "server.py", "--port", "0", "--variant", variant]
        self.proc = subprocess.Popen(argv, cwd=HERE, stdout=subprocess.PIPE, text=True)
        line = self.proc.stdout.readline()
        if not line.startswith("listening on "):
            self.close()
            raise RuntimeError(f"server did not start: {line!r}")
        self.port = int(line.split()[-1])

    def step(self, s: dict, model: Model) -> dict:
        op = s["op"]
        body = None
        if op == "create":
            method, path = "POST", "/orders"
            body = s["raw"].encode() if "raw" in s else json.dumps(s["body"]).encode()
        elif op == "list":
            method, path = "GET", "/orders"
        elif op == "get":
            method, path = "GET", f"/orders/{model.id(s['order'])}"
        elif op == "cancel":
            method, path = "POST", f"/orders/{model.id(s['order'])}/cancel"
        elif op == "request":
            method, path = s["method"], s["path"]
        else:
            raise ValueError(f"unknown op {op!r}")
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request(method, path, body=body)
            resp = conn.getresponse()
            raw = resp.read()
            return {"status": resp.status, "body": json.loads(raw) if raw else None}
        finally:
            conn.close()

    def close(self) -> None:
        self.proc.terminate()
        self.proc.wait(timeout=5)
        self.proc.stdout.close()


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            observed = sut.step(s, model)
            expected = model.expect(s)
            if not model.agrees(s, expected, observed):
                return i, expected, observed
        return None
    finally:
        sut.close()


def order(**changes: object) -> dict:
    """A valid order, with some fields changed; a field changed to `...` is left out."""
    o = {
        "customer": {"name": "a", "email": "a@a"},
        "items": [{"sku": "AAA-000", "quantity": 1, "unit_price": 0}],
        "shipping": "pickup",
    }
    o.update(changes)
    return {k: v for k, v in o.items() if v is not ...}


def item(sku: str = "AAA-000", quantity: object = 1, unit_price: object = 0) -> dict:
    return {"sku": sku, "quantity": quantity, "unit_price": unit_price}


ADDRESS = {"line": "1 Main St", "country": "DK"}


class OrdersCorpusTest(unittest.TestCase):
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
                self.assertEqual(replay(name, bug["minimal_case"]), (f["step"], f["expected"], f["observed"]))

    def test_minimal_case_ends_at_the_failing_step(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                self.assertEqual(bug["failure"]["step"], len(bug["minimal_case"]) - 1)

    def test_valid_orders_on_the_correct_variant(self) -> None:
        """Valid orders the minimal cases do not cover, read back, listed and cancelled."""
        orders = [
            order(
                customer={"name": "\U0001f600" * 50, "email": "x" * 64 + "@" + "y" * 35},
                items=[item(f"ZZZ-{i:03}", 99, 100000) for i in range(10)],
                shipping="express",
                address={"line": "é" * 100, "country": "SE"},
                note="",
            ),
            order(shipping="standard", address=ADDRESS, note="n" * 200),
            order(items=[item("BBB-002", 3, 7), item("AAA-001", 2, 5)]),
        ]
        case = [{"op": "create", "body": o} for o in orders]
        case += [{"op": "get", "order": n} for n in (1, 2, 3)]
        case += [
            {"op": "cancel", "order": 2},
            {"op": "cancel", "order": 2},
            {"op": "get", "order": 2},
            {"op": "list"},
        ]
        self.assertIsNone(replay("correct", case))

    def test_invalid_orders_on_the_correct_variant(self) -> None:
        """Each body is refused, and none of them creates an order."""
        bodies = [
            order(customer=...),
            order(items=...),
            order(shipping=...),
            order(extra=0),
            order(customer={"name": "a", "email": "a@a", "x": 0}),
            order(customer={"name": "", "email": "a@a"}),
            order(customer={"name": "a" * 51, "email": "a@a"}),
            order(customer={"name": "\ud800", "email": "a@a"}),
            order(customer={"name": "a", "email": "a"}),
            order(customer={"name": "a", "email": "a@b@c"}),
            order(customer={"name": "a", "email": "a b@c"}),
            order(customer={"name": "a", "email": "@a"}),
            order(customer={"name": "a", "email": "a" * 65 + "@a"}),
            order(customer={"name": "a", "email": "a@" + "a" * 36}),
            order(customer=None),
            order(items=[]),
            order(items=[item(f"AAA-{i:03}") for i in range(11)]),
            order(items=[item(), item()]),
            order(items=[item("aaa-000")]),
            order(items=[item("AAA-0000")]),
            order(items=[item(quantity=0)]),
            order(items=[item(quantity=100)]),
            order(items=[item(quantity=1.0)]),
            order(items=[item(quantity="1")]),
            order(items=[item(quantity=True)]),
            order(items=[item(unit_price=-1)]),
            order(items=[item(unit_price=100001)]),
            order(items=[item(unit_price=False)]),
            order(items=[{"sku": "AAA-000", "quantity": 1}]),
            order(items=[{**item(), "x": 0}]),
            order(items={"sku": "AAA-000"}),
            order(shipping="Pickup"),
            order(shipping=None),
            order(shipping="pickup", address=ADDRESS),
            order(shipping="standard"),
            order(shipping="express"),
            order(shipping="standard", address={"line": "", "country": "DK"}),
            order(shipping="standard", address={"line": "x", "country": "US"}),
            order(shipping="standard", address={"line": "x", "country": "DK", "zip": "1"}),
            order(shipping="standard", address=None),
            order(note=None),
            order(note="n" * 201),
            order(note=1),
            [order()],
            "order",
            None,
        ]
        case = [{"op": "create", "body": b} for b in bodies]
        case += [
            {"op": "create", "raw": ""},
            {"op": "create", "raw": "{"},
            {"op": "create", "raw": json.dumps(order())[:-1] + ', "shipping": "pickup"}'},
            {"op": "create", "raw": json.dumps(order()).replace('"a"', '"\\ud800"', 1)},
            {"op": "list"},
        ]
        self.assertIsNone(replay("correct", case))

    def test_paths_that_are_not_found_on_the_correct_variant(self) -> None:
        case = [{"op": "create", "body": order()}]
        case += [
            {"op": "request", "method": method, "path": path}
            for method, path in [
                ("GET", "/orders/2"),
                ("GET", "/orders/01"),
                ("GET", "/orders/0"),
                ("GET", "/orders/-1"),
                ("GET", "/orders/x"),
                ("POST", "/orders/2/cancel"),
                ("GET", "/orders/1/cancel"),
                ("POST", "/orders/1"),
                ("PUT", "/orders/1"),
                ("DELETE", "/orders/1"),
                ("PATCH", "/orders"),
                ("GET", "/"),
                ("GET", "/orders/"),
            ]
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus"], cwd=HERE, capture_output=True
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
