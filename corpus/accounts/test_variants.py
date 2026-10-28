"""Checks the accounts corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the response that expected.json records.

Steps name accounts by the `open` step that created them, or by a literal id (SPEC.md), so the model learns
each account's id from the server's answer to that `open`. An `open`'s expected id is "new": any id not
returned before.
"""

import http.client
import json
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}

sys.path.insert(0, str(HERE))
import server  # noqa: E402


class Model:
    """The state SPEC.md describes, and the response it requires for each step."""

    def __init__(self) -> None:
        self.ids: list[int] = []  # the id of each opened account, by `open` step
        self.issued: set[int] = set()
        self.balances: dict[int, int] = {}

    def id(self, ref: int) -> int:
        return self.ids[ref - 1]

    def target(self, s: dict) -> int:
        """The account a step acts on: by its `open` step (`account`), or by its id (`id`)."""
        return self.id(s["account"]) if "account" in s else s["id"]

    def expect(self, s: dict) -> dict:
        op = s["op"]
        if op == "open":
            return {"status": 201, "body": {"id": "new", "balance": 0}}
        if op == "get":
            id = self.target(s)
            if id not in self.balances:
                return error(404, "not_found")
            return {"status": 200, "body": {"id": id, "balance": self.balances[id]}}
        if op in ("deposit", "withdraw"):
            id, n = self.target(s), s["amount"]
            if n <= 0:
                return error(400, "invalid_amount")
            if id not in self.balances:
                return error(404, "not_found")
            if op == "withdraw" and n > self.balances[id]:
                return error(409, "insufficient_funds")
            self.balances[id] += n if op == "deposit" else -n
            return {"status": 200, "body": {"balance": self.balances[id]}}
        if op == "transfer":
            source, target, n = self.id(s["from"]), self.id(s["to"]), s["amount"]
            if n <= 0:
                return error(400, "invalid_amount")
            if source not in self.balances or target not in self.balances:
                return error(404, "not_found")
            if n > self.balances[source]:
                return error(409, "insufficient_funds")
            self.balances[source] -= n
            self.balances[target] += n
            body = {"from_balance": self.balances[source], "to_balance": self.balances[target]}
            return {"status": 200, "body": body}
        if op == "close":
            id = self.target(s)
            if id not in self.balances:
                return error(404, "not_found")
            if self.balances[id] != 0:
                return error(409, "balance_not_zero")
            del self.balances[id]
            return {"status": 204, "body": None}
        raise ValueError(f"unknown op {op!r}")

    def agrees(self, s: dict, expected: dict, observed: dict) -> bool:
        """Whether `observed` is a response SPEC.md allows, and if so, updates the model with it."""
        if s["op"] != "open" or observed["status"] != 201:
            return expected == observed
        body = observed["body"]
        id = body.get("id") if isinstance(body, dict) else None
        if not isinstance(id, int) or isinstance(id, bool) or id in self.issued:
            return False
        if body != {"id": id, "balance": 0}:
            return False
        self.ids.append(id)
        self.issued.add(id)
        self.balances[id] = 0
        return True


def error(status: int, code: str) -> dict:
    return {"status": status, "body": {"error": code}}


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
        if op == "open":
            method, path = "POST", "/accounts"
        elif op == "get":
            method, path = "GET", f"/accounts/{model.target(s)}"
        elif op == "close":
            method, path = "DELETE", f"/accounts/{model.target(s)}"
        elif op in ("deposit", "withdraw"):
            method, path = "POST", f"/accounts/{model.target(s)}/{op}"
            body = {"amount": s["amount"]}
        elif op == "transfer":
            method, path = "POST", "/transfers"
            body = {"from": model.id(s["from"]), "to": model.id(s["to"]), "amount": s["amount"]}
        else:
            raise ValueError(f"unknown op {op!r}")
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            data = json.dumps(body).encode() if body is not None else None
            conn.request(method, path, body=data)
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


class AccountsCorpusTest(unittest.TestCase):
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

    def test_errors_and_self_transfer_on_the_correct_variant(self) -> None:
        """Paths the minimal cases do not cover, against the correct variant."""
        case = [
            {"op": "open"},
            {"op": "withdraw", "account": 1, "amount": 1},
            {"op": "deposit", "account": 1, "amount": 5},
            {"op": "transfer", "from": 1, "to": 1, "amount": 5},
            {"op": "transfer", "from": 1, "to": 1, "amount": 6},
            {"op": "close", "account": 1},
            {"op": "open"},
            {"op": "transfer", "from": 1, "to": 2, "amount": 5},
            {"op": "get", "account": 2},
            {"op": "close", "account": 1},
            {"op": "get", "account": 1},
            {"op": "deposit", "account": 1, "amount": 1},
            {"op": "deposit", "account": 2, "amount": -1},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus"], cwd=HERE, capture_output=True
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
