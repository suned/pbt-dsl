"""Checks the sessions corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the response that expected.json records.

The service reads the wall clock, and the minimal cases need time to pass, so the server runs in this
process with its `now` replaced by a clock that only a `timestep` step moves. Times in expected.json count
seconds after the case started (SPEC.md); the model works in those, and observed `expires_at` values are
converted to them. Steps name sessions by the `create` step that made them; a `create`'s expected token is
"new": any token not returned before.
"""

import http.client
import json
import subprocess
import sys
import threading
import unittest
from http.server import HTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
START = 2_000_000_000  # the fake clock's start, in seconds since the Unix epoch

sys.path.insert(0, str(HERE))
import server  # noqa: E402


class Model:
    """The state SPEC.md describes, and the response it requires for each step."""

    def __init__(self) -> None:
        self.now = 0
        self.tokens: list[str] = []  # the token of each created session, by `create` step
        self.issued: set[str] = set()
        self.sessions: dict[str, tuple[int, int]] = {}  # token -> (ttl, expires_at)

    def token(self, s: dict) -> str:
        """The session a step acts on: by its `create` step (`session`), or a literal `token`."""
        return self.tokens[s["session"] - 1] if "session" in s else s["token"]

    def expect(self, s: dict) -> dict | None:
        op = s["op"]
        if op == "timestep":
            self.now += s["seconds"]
            return None
        if op == "create":
            n = s["ttl"]
            if not isinstance(n, int) or isinstance(n, bool):
                return error(400, "invalid_request")
            if n < 1 or n > server.MAX_TTL:
                return error(400, "invalid_ttl")
            return {"status": 201, "body": {"token": "new", "expires_at": self.now + n}}
        token = self.token(s)
        if token not in self.sessions:
            return error(404, "not_found")
        ttl, expires_at = self.sessions[token]
        if op == "delete":
            del self.sessions[token]
            return {"status": 204, "body": None}
        if self.now >= expires_at:
            return error(401, "expired")
        if op == "get":
            return {"status": 200, "body": {"expires_at": expires_at}}
        if op == "refresh":
            self.sessions[token] = (ttl, self.now + ttl)
            return {"status": 200, "body": {"expires_at": self.now + ttl}}
        raise ValueError(f"unknown op {op!r}")

    def agrees(self, s: dict, expected: dict | None, observed: dict | None) -> bool:
        """Whether `observed` is a response SPEC.md allows, and if so, updates the model with it."""
        if s["op"] != "create" or observed["status"] != 201:
            return expected == observed
        body = observed["body"]
        token = body.get("token") if isinstance(body, dict) else None
        if not isinstance(token, str) or token in self.issued:
            return False
        if body != {"token": token, "expires_at": expected["body"]["expires_at"]}:
            return False
        self.tokens.append(token)
        self.issued.add(token)
        self.sessions[token] = (s["ttl"], body["expires_at"])
        return True


def error(status: int, code: str) -> dict:
    return {"status": status, "body": {"error": code}}


class Server:
    """The service in this process, on a free port, with a clock that moves only when told to."""

    def __init__(self, variant: str) -> None:
        self.now = START
        server.VARIANT = variant
        server.sessions.clear()
        server.now = lambda: self.now
        self.http = HTTPServer(("127.0.0.1", 0), server.Handler)
        self.port = self.http.server_address[1]
        self.thread = threading.Thread(target=self.http.serve_forever, daemon=True)
        self.thread.start()

    def step(self, s: dict, model: Model) -> dict | None:
        op = s["op"]
        body = None
        if op == "timestep":
            self.now += s["seconds"]
            return None
        if op == "create":
            method, path, body = "POST", "/sessions", {"ttl": s["ttl"]}
        elif op == "get":
            method, path = "GET", f"/sessions/{model.token(s)}"
        elif op == "delete":
            method, path = "DELETE", f"/sessions/{model.token(s)}"
        elif op == "refresh":
            method, path = "POST", f"/sessions/{model.token(s)}/refresh"
        else:
            raise ValueError(f"unknown op {op!r}")
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            data = json.dumps(body).encode() if body is not None else None
            conn.request(method, path, body=data)
            resp = conn.getresponse()
            raw = resp.read()
            return {"status": resp.status, "body": relative(json.loads(raw)) if raw else None}
        finally:
            conn.close()

    def close(self) -> None:
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)


def relative(body: object) -> object:
    """A response body with `expires_at` counted in seconds after the case started."""
    if isinstance(body, dict) and isinstance(body.get("expires_at"), int):
        return {**body, "expires_at": body["expires_at"] - START}
    return body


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


class SessionsCorpusTest(unittest.TestCase):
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

    def test_each_bug_needs_time_to_pass(self) -> None:
        """Without its timesteps, no minimal case tells a bug variant from the correct one (SPEC.md)."""
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                case = [s for s in bug["minimal_case"] if s["op"] != "timestep"]
                self.assertIsNone(replay(name, case))

    def test_errors_refresh_and_delete_on_the_correct_variant(self) -> None:
        """Paths the minimal cases do not cover, against the correct variant."""
        case = [
            {"op": "create", "ttl": 0},
            {"op": "create", "ttl": server.MAX_TTL + 1},
            {"op": "create", "ttl": "1"},
            {"op": "get", "token": "unknown"},
            {"op": "refresh", "token": "unknown"},
            {"op": "delete", "token": "unknown"},
            {"op": "create", "ttl": 3},
            {"op": "create", "ttl": server.MAX_TTL},
            {"op": "timestep", "seconds": 2},
            {"op": "refresh", "session": 1},
            {"op": "timestep", "seconds": 2},
            {"op": "get", "session": 1},
            {"op": "timestep", "seconds": 1},
            {"op": "get", "session": 1},
            {"op": "refresh", "session": 1},
            {"op": "delete", "session": 1},
            {"op": "get", "session": 1},
            {"op": "delete", "session": 1},
            {"op": "get", "session": 2},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus"], cwd=HERE, capture_output=True
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
