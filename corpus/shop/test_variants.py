"""Checks the shop corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against the three services, each a fresh process, and
compared step by step with a small model of SPEC.md. The correct variant must agree with the model on every
case; each bug variant must first disagree at the step and with the outcome that expected.json records.

Every service is started with the variant, as the acceptance tests start them. Checkout reaches payments
through a proxy in this process, which passes every call on unless the step says otherwise for a charge
(`payments`: one answer per charge): `pass`, `reset` (the connection is closed without passing the call on)
or `applied-then-reset` (the call is passed on and applied, and the connection closed without its answer).
It stands in for the network between the services, which the framework controls.

Steps:

- `{"op": "stock", "sku": <sku>, "quantity": <q>, "price": <p>}` (or `"body"` in place of both) and
  `{"op": "get_stock", "sku": <sku>}`, to inventory;
- `{"op": "account", "account": <a>, "balance": <b>}` (or `"body"`) and `{"op": "get_account", "account":
  <a>}`, to payments;
- `{"op": "order", "account": <a>, "sku": <sku>, "quantity": <q>, "payments": [<answer>, ...]}` (or
  `"body"` in place of the three), `{"op": "get_order", "order": <o>}` and `{"op": "cancel", "order": <o>}`,
  to checkout.

An order `<o>` is an integer, the index of an order in the order they were placed, or text, an id used as
it is. The id of a placed order is shown as `"new"`.
"""

import http.client
import json
import subprocess
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}

sys.path.insert(0, str(HERE / "inventory"))
import server as inventory  # noqa: E402

TEXT_CHARS = set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")


def start(argv: list[str], cwd: Path) -> tuple[subprocess.Popen, int]:
    proc = subprocess.Popen(argv, cwd=cwd, stdout=subprocess.PIPE, text=True)
    line = proc.stdout.readline()
    if not line.startswith("listening on "):
        proc.terminate()
        raise RuntimeError(f"unexpected first line from {argv}: {line!r}")
    return proc, int(line.split()[-1])


class Network:
    """The network from checkout to payments, answering each charge as the current step says."""

    def __init__(self, payments: int) -> None:
        self.answers: list[str] = []
        network = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                answer = "pass"
                if self.path == "/charges" and network.answers:
                    answer = network.answers.pop(0)
                if answer == "reset":
                    self.close_connection = True
                    return
                headers = {k: v for k, v in self.headers.items() if k.lower() in ("content-type", "idempotency-key")}
                conn = http.client.HTTPConnection("127.0.0.1", payments, timeout=5)
                try:
                    conn.request("POST", self.path, body=body, headers=headers)
                    resp = conn.getresponse()
                    status, raw = resp.status, resp.read()
                finally:
                    conn.close()
                if answer == "applied-then-reset":
                    self.close_connection = True
                    return
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, format: str, *args: object) -> None:
                pass

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.http.server_address[1]
        self.thread = threading.Thread(target=self.http.serve_forever, args=(0.01,), daemon=True)
        self.thread.start()

    def close(self) -> None:
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)


class Shop:
    """The three services, each a process on a free port, with checkout wired to the other two."""

    def __init__(self, variant: str) -> None:
        self.procs: list[subprocess.Popen] = []
        self.network = None
        try:
            inv, self.inventory = start([sys.executable, "server.py", "--port", "0", "--variant", variant],
                                        HERE / "inventory")
            self.procs.append(inv)
            pay, self.payments = start([sys.executable, "server.py", "--port", "0", "--variant", variant],
                                       HERE / "payments")
            self.procs.append(pay)
            self.network = Network(self.payments)
            co, self.checkout = start(
                ["node", "server.js", "--port", "0", "--variant", variant,
                 "--inventory", f"http://127.0.0.1:{self.inventory}",
                 "--payments", f"http://127.0.0.1:{self.network.port}"],
                HERE / "checkout",
            )
            self.procs.append(co)
        except BaseException:
            self.close()
            raise
        self.ids: list[str] = []  # order ids, in the order they were placed

    def order(self, o: int | str) -> str:
        return self.ids[o] if isinstance(o, int) else o

    def request(self, port: int, method: str, path: str, body: object = None) -> dict:
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        try:
            data = None if body is None else json.dumps(body)
            conn.request(method, path, body=data, headers={"Content-Type": "application/json"})
            resp = conn.getresponse()
            raw = resp.read()
            return {"status": resp.status, "body": json.loads(raw) if raw else None}
        finally:
            conn.close()

    def step(self, s: dict) -> dict:
        op = s["op"]
        if op == "stock":
            body = s.get("body", {"quantity": s.get("quantity"), "price": s.get("price")})
            return self.request(self.inventory, "PUT", f"/stock/{quote(s['sku'], safe='')}", body)
        if op == "get_stock":
            return self.request(self.inventory, "GET", f"/stock/{quote(s['sku'], safe='')}")
        if op == "account":
            body = s.get("body", {"balance": s.get("balance")})
            return self.request(self.payments, "PUT", f"/accounts/{quote(s['account'], safe='')}", body)
        if op == "get_account":
            return self.request(self.payments, "GET", f"/accounts/{quote(s['account'], safe='')}")
        if op == "order":
            self.network.answers = list(s.get("payments", []))
            body = s.get("body", {k: s.get(k) for k in ("account", "sku", "quantity")})
            result = self.request(self.checkout, "POST", "/orders", body)
            self.network.answers = []
            data = result["body"]
            if result["status"] == 201 and isinstance(data, dict) and isinstance(data.get("id"), str):
                if data["id"] in self.ids:
                    raise AssertionError(f"order id {data['id']} returned twice")
                self.ids.append(data["id"])
                result["body"] = {**data, "id": "new"}
            return result
        if op == "get_order":
            return self.with_index(self.request(self.checkout, "GET", f"/orders/{quote(self.order(s['order']))}"))
        if op == "cancel":
            return self.with_index(
                self.request(self.checkout, "POST", f"/orders/{quote(self.order(s['order']))}/cancel"))
        raise ValueError(f"unknown op {op!r}")

    def with_index(self, result: dict) -> dict:
        """An order's id as the index it was placed at, as the steps name it."""
        data = result["body"]
        if isinstance(data, dict) and data.get("id") in self.ids:
            result["body"] = {**data, "id": self.ids.index(data["id"])}
        return result

    def close(self) -> None:
        for proc in self.procs:
            proc.terminate()
            proc.wait(timeout=5)
            proc.stdout.close()
        if self.network is not None:
            self.network.close()


def is_text(v: object) -> bool:
    return isinstance(v, str) and 1 <= len(v) <= 32 and set(v) <= TEXT_CHARS


def is_count(v: object, low: int, high: int) -> bool:
    return type(v) is int and low <= v <= high


def outcome(status: int, body: dict | None) -> dict:
    return {"status": status, "body": body}


class Model:
    """The state SPEC.md describes across the three services, and the response it requires for each step."""

    def __init__(self) -> None:
        self.stock: dict[str, dict] = {}  # by SKU: available, price
        self.balances: dict[str, int] = {}
        self.orders: list[dict] = []  # in the order they were placed: account, sku, quantity, amount, status

    def order(self, o: int | str) -> tuple[int, dict] | None:
        if isinstance(o, int):
            return o, self.orders[o]
        return None

    def expect(self, s: dict) -> dict:
        op = s["op"]
        if op == "stock":
            body = s.get("body", {"quantity": s.get("quantity"), "price": s.get("price")})
            if not (is_text(s["sku"]) and isinstance(body, dict) and set(body) == {"quantity", "price"}
                    and is_count(body["quantity"], 0, 1_000_000) and is_count(body["price"], 1, 100_000)):
                return outcome(400, {"error": "invalid_stock"})
            self.stock[s["sku"]] = {"available": body["quantity"], "price": body["price"]}
            return outcome(200, {"sku": s["sku"], **self.stock[s["sku"]]})
        if op == "get_stock":
            if s["sku"] not in self.stock:
                return outcome(404, {"error": "not_found"})
            return outcome(200, {"sku": s["sku"], **self.stock[s["sku"]]})
        if op == "account":
            body = s.get("body", {"balance": s.get("balance")})
            if not (is_text(s["account"]) and isinstance(body, dict) and set(body) == {"balance"}
                    and is_count(body["balance"], 0, 10_000_000)):
                return outcome(400, {"error": "invalid_balance"})
            self.balances[s["account"]] = body["balance"]
            return outcome(200, {"account": s["account"], "balance": body["balance"]})
        if op == "get_account":
            if s["account"] not in self.balances:
                return outcome(404, {"error": "not_found"})
            return outcome(200, {"account": s["account"], "balance": self.balances[s["account"]]})
        if op == "order":
            body = s.get("body", {k: s.get(k) for k in ("account", "sku", "quantity")})
            if not (isinstance(body, dict) and set(body) == {"account", "sku", "quantity"} and is_text(body["account"])
                    and is_text(body["sku"]) and is_count(body["quantity"], 1, 100)):
                return outcome(400, {"error": "invalid_order"})
            account, sku, quantity = body["account"], body["sku"], body["quantity"]
            if sku not in self.stock:
                return outcome(404, {"error": "unknown_sku"})
            if quantity > self.stock[sku]["available"]:
                return outcome(409, {"error": "out_of_stock"})
            if account not in self.balances:
                return outcome(404, {"error": "unknown_account"})
            amount = self.stock[sku]["price"] * quantity
            if amount > self.balances[account]:
                return outcome(402, {"error": "insufficient_funds"})
            self.stock[sku]["available"] -= quantity
            self.balances[account] -= amount
            order = {"account": account, "sku": sku, "quantity": quantity, "amount": amount, "status": "placed"}
            self.orders.append(order)
            return outcome(201, {"id": "new", **order})
        if op in ("get_order", "cancel"):
            found = self.order(s["order"])
            if found is None:
                return outcome(404, {"error": "not_found"})
            index, order = found
            if op == "cancel" and order["status"] == "placed":
                order["status"] = "cancelled"
                self.stock[order["sku"]]["available"] += order["quantity"]
                self.balances[order["account"]] += order["amount"]
            return outcome(200, {"id": index, **order})
        raise ValueError(f"unknown op {op!r}")


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None."""
    shop = Shop(variant)
    model = Model()
    try:
        for i, s in enumerate(case):
            observed = shop.step(s)
            expected = model.expect(s)
            if observed != expected:
                return i, expected, observed
        return None
    finally:
        shop.close()


class ShopCorpusTest(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(set(MANIFEST["variants"]), set(inventory.VARIANTS))

    def test_every_service_accepts_the_same_variants(self) -> None:
        payments = (HERE / "payments" / "server.py").read_text()
        checkout = (HERE / "checkout" / "server.js").read_text()
        for name in inventory.VARIANTS:
            with self.subTest(variant=name):
                self.assertIn(f'"{name}",', payments)
                self.assertIn(f'"{name}",', checkout)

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

    def test_each_bug_needs_two_services(self) -> None:
        """No bug shows in the public requests of one service alone (SPEC.md): every minimal case acts on,
        or reads from, at least two services, or needs the network between them."""
        service = {"stock": "inventory", "get_stock": "inventory", "account": "payments",
                   "get_account": "payments", "order": "checkout", "get_order": "checkout", "cancel": "checkout"}
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                touched = {service[s["op"]] for s in bug["minimal_case"]}
                self.assertGreaterEqual(len(touched), 2)

    def test_paths_the_minimal_cases_do_not_cover(self) -> None:
        case = [
            {"op": "stock", "sku": "A", "body": {"quantity": 1}},
            {"op": "stock", "sku": "A", "quantity": 1, "price": 0},
            {"op": "stock", "sku": "A", "quantity": -1, "price": 1},
            {"op": "stock", "sku": "A", "quantity": True, "price": 1},
            {"op": "stock", "sku": "A b", "quantity": 1, "price": 1},
            {"op": "get_stock", "sku": "A"},
            {"op": "account", "account": "a", "body": {"balance": 1, "extra": 1}},
            {"op": "account", "account": "a", "balance": 10_000_001},
            {"op": "get_account", "account": "a"},
            {"op": "order", "body": {"account": "a", "sku": "A"}},
            {"op": "order", "account": "a", "sku": "A", "quantity": 0},
            {"op": "order", "account": "a", "sku": "A", "quantity": 101},
            {"op": "order", "account": "a", "sku": "A", "quantity": 1},
            {"op": "stock", "sku": "A", "quantity": 1_000_000, "price": 100_000},
            {"op": "account", "account": "a", "balance": 10_000_000},
            {"op": "order", "account": "a", "sku": "A", "quantity": 100},
            {"op": "order", "account": "a", "sku": "A", "quantity": 1},
            {"op": "account", "account": "a", "balance": 10_000_000},
            {"op": "order", "account": "a", "sku": "A", "quantity": 1, "payments": ["reset", "pass"]},
            {"op": "order", "account": "a", "sku": "A", "quantity": 1, "payments": ["applied-then-reset", "pass"]},
            {"op": "order", "account": "b", "sku": "A", "quantity": 1},
            {"op": "stock", "sku": "B", "quantity": 2, "price": 3},
            {"op": "order", "account": "a", "sku": "B", "quantity": 2},
            {"op": "get_stock", "sku": "B"},
            {"op": "cancel", "order": 3},
            {"op": "cancel", "order": 3},
            {"op": "get_stock", "sku": "B"},
            {"op": "get_order", "order": 0},
            {"op": "get_order", "order": 1},
            {"op": "get_order", "order": 2},
            {"op": "get_order", "order": 3},
            {"op": "get_order", "order": "ord_missing"},
            {"op": "cancel", "order": "ord_missing"},
            {"op": "get_stock", "sku": "A"},
            {"op": "get_account", "account": "a"},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        for argv, cwd in (
            ([sys.executable, "server.py", "--variant", "bogus"], HERE / "inventory"),
            ([sys.executable, "server.py", "--variant", "bogus"], HERE / "payments"),
            (["node", "server.js", "--port", "0", "--variant", "bogus", "--inventory", "http://127.0.0.1:1",
              "--payments", "http://127.0.0.1:1"], HERE / "checkout"),
        ):
            with self.subTest(service=cwd.name):
                result = subprocess.run(argv, cwd=cwd, capture_output=True, timeout=10)
                self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
