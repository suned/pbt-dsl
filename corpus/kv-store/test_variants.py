"""Checks the kv-store corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the response that expected.json records.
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
        self.store: dict[str, str] = {}

    def step(self, s: dict) -> dict:
        op, key = s["op"], s.get("key")
        if op == "put":
            status = 200 if key in self.store else 201
            self.store[key] = s["value"]
            return {"status": status, "body": ""}
        if op == "get":
            if key not in self.store:
                return {"status": 404, "body": ""}
            return {"status": 200, "body": self.store[key]}
        if op == "delete":
            if self.store.pop(key, None) is None:
                return {"status": 404, "body": ""}
            return {"status": 204, "body": ""}
        if op == "size":
            return {"status": 200, "body": str(len(self.store))}
        raise ValueError(f"unknown op {op!r}")


class Server:
    def __init__(self, variant: str) -> None:
        argv = [a.format(port=0, variant=variant) for a in MANIFEST["start"]]
        argv[0] = sys.executable
        self.proc = subprocess.Popen(argv, cwd=HERE, stdout=subprocess.PIPE, text=True)
        line = self.proc.stdout.readline()
        if not line.startswith("listening on "):
            self.close()
            raise RuntimeError(f"server did not start: {line!r}")
        self.port = int(line.split()[-1])

    def step(self, s: dict) -> dict:
        if s["op"] == "size":
            method, path = "GET", "/size"
        else:
            method, path = s["op"].upper(), f"/kv/{s['key']}"
        body = s.get("value")
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request(method, path, body=body.encode() if body is not None else None)
            resp = conn.getresponse()
            return {"status": resp.status, "body": resp.read().decode()}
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
            expected, observed = model.step(s), sut.step(s)
            if expected != observed:
                return i, expected, observed
        return None
    finally:
        sut.close()


class KvStoreCorpusTest(unittest.TestCase):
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

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus"], cwd=HERE, capture_output=True
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
