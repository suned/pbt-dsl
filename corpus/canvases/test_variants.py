"""Checks the canvases corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. A step agrees with the model when its response and its events are the ones SPEC.md
requires, and it stays within SPEC.md's bounds on time and memory. The correct variant must agree with the
model on every case; each bug variant must first disagree at the step that expected.json records, with the
right response and events, and exceed the bound it records by at least as much as it records.

The server runs in this process. Time is measured from before the request is sent: to after the response is
read, and to when the analytics listener has read an event in full. Events are sent in the background, so
after the response the check waits for as many as the model expects. Memory is what `tracemalloc` traces:
the bytes Python has allocated and not freed, less what it had allocated once the server was ready. Its peak
during each step must stay within SPEC.md's fixed allowance, which stands for the memory limit the service
runs under. That counts what the service needs without depending on how the platform's allocator returns
memory, which is the framework's concern, not the entry's.
"""

import gc
import http.client
import json
import socket
import subprocess
import sys
import threading
import time
import tracemalloc
import unittest
from http.server import HTTPServer
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}

sys.path.insert(0, str(HERE))
import server  # noqa: E402

PUT_MS, SLOW_MS, FAST_MS = 500, 100, 150  # a PUT or fill that succeeds touches every pixel; else fast
INVALID_MS = 50  # refusing an invalid name
EVENT_MS = 150
MEMORY = 14 * 1024 * 1024  # above what the service needed when it became ready, at every moment
EVENT_WAIT = 2.0  # seconds to wait for an expected event before giving up


def outcome(status: int, body: object = "", connections: list | None = None) -> dict:
    return {"status": status, "body": body, "connections": connections or []}


def error(status: int, code: str) -> dict:
    return outcome(status, {"error": code})


def created(name: str) -> dict:
    """The event SPEC.md requires when a canvas is created: one request to the analytics service."""
    return {"to": "analytics", "method": "POST", "path": "/capture", "body": {"event": "canvas_created", "name": name}}


def as_put(s: dict) -> dict:
    """`put_invalid` is a PUT of a 1 by 1 canvas whose name the service must refuse."""
    if s["op"] == "put_invalid":
        return {"op": "put", "name": s["name"], "width": 1, "height": 1}
    return s


class Model:
    """The state SPEC.md describes, and the outcome it requires for each step."""

    def __init__(self) -> None:
        self.canvases: dict[str, tuple[int, int, str]] = {}

    def expect(self, s: dict) -> tuple[dict, int]:
        """The outcome of the step, and the time its response may take in milliseconds."""
        s = as_put(s)
        op, name = s["op"], s["name"]
        if not 1 <= len(name) <= server.MAX_NAME or not server.NAME.fullmatch(name):
            return error(400, "invalid_name"), INVALID_MS
        if op == "put":
            w, h = s["width"], s["height"]
            if not all(isinstance(n, int) and 1 <= n <= server.MAX_SIDE for n in (w, h)):
                return error(400, "invalid_size"), FAST_MS
            if sum(cw * ch for cw, ch, _ in self.canvases.values()) + w * h > server.CAPACITY:
                return error(507, "full"), FAST_MS
            new = name not in self.canvases
            self.canvases[name] = (w, h, "#ffffff")
            body = {"width": w, "height": h}
            return outcome(201, body, [created(name)]) if new else outcome(200, body), PUT_MS
        if name not in self.canvases:
            return error(404, "not_found"), FAST_MS
        w, h, colour = self.canvases[name]
        if op == "fill":
            if not server.COLOUR.fullmatch(s["colour"]):
                return error(400, "invalid_colour"), FAST_MS
            self.canvases[name] = (w, h, s["colour"])
            return outcome(204), SLOW_MS
        if op == "get":
            if s["x"] >= w or s["y"] >= h:
                return error(404, "not_found"), FAST_MS
            return outcome(200, {"colour": colour}), FAST_MS
        if op == "delete":
            del self.canvases[name]
            return outcome(204), FAST_MS
        raise ValueError(f"unknown op {op!r}")


class Listener:
    """The analytics service: records each request's method, path and JSON body, and when it was read in
    full, and answers `204`."""

    def __init__(self) -> None:
        self.log: list[tuple[float, dict]] = []
        self.socket = socket.create_server(("127.0.0.1", 0))
        self.address = self.socket.getsockname()
        self.thread = threading.Thread(target=self.serve, daemon=True)
        self.thread.start()

    def serve(self) -> None:
        while True:
            try:
                conn, _ = self.socket.accept()
            except OSError:
                return
            with conn:
                conn.settimeout(2)
                data = b""
                try:
                    while chunk := conn.recv(4096):
                        data += chunk
                except OSError:
                    pass
                at = time.perf_counter()
                head, _, body = data.partition(b"\r\n\r\n")
                method, path, _ = head.split(b"\r\n", 1)[0].decode().split(" ", 2)
                self.log.append((at, {"to": "analytics", "method": method, "path": path, "body": json.loads(body)}))
                try:
                    conn.sendall(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                except OSError:
                    pass

    def close(self) -> None:
        self.socket.close()
        self.thread.join(timeout=5)


class Server:
    """The service in this process, on a free port, reporting to a local analytics listener, with its
    memory traced from the moment it is ready."""

    def __init__(self, variant: str) -> None:
        server.VARIANT = variant
        server.canvases.clear()
        server.trash.clear()
        server.queued.clear()
        self.analytics = Listener()
        server.ANALYTICS, server.ANALYTICS_PATH = self.analytics.address, "/capture"
        self.http = HTTPServer(("127.0.0.1", 0), server.Handler)
        self.port = self.http.server_address[1]
        self.thread = threading.Thread(target=self.http.serve_forever, daemon=True)
        self.thread.start()
        tracemalloc.start()
        self.ready = self.memory()

    @staticmethod
    def memory() -> int:
        gc.collect()
        return tracemalloc.get_traced_memory()[0]

    def step(self, s: dict, events: int) -> tuple[dict, float, list[float], int, int]:
        """The outcome, the time the response took and the time each event took in milliseconds, and the
        most memory held during the step and the memory held at its end. Waits for `events` events after
        the response."""
        s = as_put(s)
        name = quote(s["name"], safe="")
        if s["op"] == "put":
            method, path, body = "PUT", f"/canvases/{name}", {"width": s["width"], "height": s["height"]}
        elif s["op"] == "fill":
            method, path, body = "POST", f"/canvases/{name}/fill", {"colour": s["colour"]}
        elif s["op"] == "get":
            method, path, body = "GET", f"/canvases/{name}/pixels/{s['x']}/{s['y']}", None
        else:
            method, path, body = "DELETE", f"/canvases/{name}", None
        seen = len(self.analytics.log)
        tracemalloc.reset_peak()
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        try:
            data = json.dumps(body).encode() if body is not None else None
            headers = {"Content-Type": "application/json"} if data else {}
            start = time.perf_counter()
            conn.request(method, path, body=data, headers=headers)
            resp = conn.getresponse()
            raw = resp.read()
            elapsed = (time.perf_counter() - start) * 1000
        finally:
            conn.close()
        deadline = time.perf_counter() + EVENT_WAIT
        while len(self.analytics.log) - seen < events and time.perf_counter() < deadline:
            time.sleep(0.005)
        new = self.analytics.log[seen:]
        observed = outcome(resp.status, json.loads(raw) if raw else "", [record for _, record in new])
        peak = tracemalloc.get_traced_memory()[1]
        return observed, elapsed, [(at - start) * 1000 for at, _ in new], peak - self.ready, self.memory() - self.ready

    def close(self) -> None:
        tracemalloc.stop()
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)
        self.analytics.close()
        server.ANALYTICS = None
        server.canvases.clear()
        server.trash.clear()


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first step that disagrees with the model, or None.

    When a bound was exceeded, `expected` gives it as `{"at_most": <bound>}` and `observed` gives the
    measurement as `{"measured": <value>}`, beside the response or the event it belongs to."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            expected, time_ms = model.expect(s)
            observed, elapsed, event_ms, peak, _ = sut.step(s, len(expected["connections"]))
            if observed != expected:
                return i, expected, observed
            if elapsed > time_ms:
                return i, {**expected, "elapsed_ms": {"at_most": time_ms}}, {
                    **observed,
                    "elapsed_ms": {"measured": elapsed},
                }
            for k, ms in enumerate(event_ms):
                if ms > EVENT_MS:
                    return i, with_event(expected, k, {"at_most": EVENT_MS}), with_event(
                        observed, k, {"measured": ms}
                    )
            if peak > MEMORY:
                return i, {**expected, "memory": {"at_most": MEMORY}}, {**observed, "memory": {"measured": peak}}
        return None
    finally:
        sut.close()


def with_event(o: dict, k: int, elapsed: dict) -> dict:
    connections = [dict(c) for c in o["connections"]]
    connections[k]["elapsed_ms"] = elapsed
    return {**o, "connections": connections}


def responses_only(case: list[dict], variant: str) -> tuple[int, dict, dict] | None:
    """As `replay`, comparing only the responses."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            expected, _ = model.expect(s)
            observed, *_ = sut.step(s, 0)
            if (observed["status"], observed["body"]) != (expected["status"], expected["body"]):
                return i, expected, observed
        return None
    finally:
        sut.close()


def agrees(recorded: object, actual: object) -> bool:
    """Whether an outcome agrees with expected.json: `{"at_least": n}` there is met by a measurement of at
    least `n`, and everything else must be equal."""
    if isinstance(recorded, dict) and "at_least" in recorded:
        return isinstance(actual, dict) and actual.get("measured", -1) >= recorded["at_least"]
    if isinstance(recorded, dict):
        return isinstance(actual, dict) and recorded.keys() == actual.keys() and all(
            agrees(recorded[k], actual[k]) for k in recorded
        )
    if isinstance(recorded, list):
        return isinstance(actual, list) and len(recorded) == len(actual) and all(
            agrees(r, a) for r, a in zip(recorded, actual)
        )
    return recorded == actual


class CanvasesCorpusTest(unittest.TestCase):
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
                self.assertTrue(agrees(f["expected"], expected), f"expected {expected}")
                self.assertTrue(agrees(f["observed"], observed), f"observed {observed}")

    def test_minimal_case_ends_at_the_failing_step(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                self.assertEqual(bug["failure"]["step"], len(bug["minimal_case"]) - 1)

    def test_each_bug_answers_every_request_correctly(self) -> None:
        """Only time, memory and when events arrive tell a bug variant from the correct one (SPEC.md)."""
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                self.assertIsNone(responses_only(bug["minimal_case"], name))

    def test_correct_variant_within_bounds_on_large_canvases(self) -> None:
        """Paths the minimal cases do not cover, against the correct variant, at the largest sizes."""
        big = {"width": server.MAX_SIDE, "height": server.MAX_SIDE}
        case = [
            {"op": "get", "name": "a", "x": 0, "y": 0},
            {"op": "fill", "name": "a", "colour": "#000000"},
            {"op": "delete", "name": "a"},
            {"op": "put_invalid", "name": "a" * 40 + "!"},
            {"op": "put", "name": "a-", "width": 1, "height": 1},
            {"op": "put", "name": "-a", "width": 1, "height": 1},
            {"op": "put", "name": "a--b", "width": 1, "height": 1},
            {"op": "put", "name": "a" * (server.MAX_NAME + 1), "width": 1, "height": 1},
            {"op": "put", "name": "a", "width": 0, "height": 1},
            {"op": "put", "name": "a", "width": 1, "height": server.MAX_SIDE + 1},
            {"op": "put", "name": "a", **big},
            {"op": "get", "name": "a", "x": server.MAX_SIDE - 1, "y": server.MAX_SIDE - 1},
            {"op": "fill", "name": "a", "colour": "#FF0000"},
            {"op": "fill", "name": "a", "colour": "#ff8000"},
            {"op": "fill", "name": "a", "colour": "#102030"},
            {"op": "get", "name": "a", "x": 5, "y": 7},
            {"op": "get", "name": "a", "x": server.MAX_SIDE, "y": 0},
            {"op": "put", "name": "sky-2", "width": 1, "height": 1},
            {"op": "put", "name": "a", **big},
            {"op": "get", "name": "a", "x": 0, "y": 0},
            {"op": "delete", "name": "a"},
            {"op": "put", "name": "sky-2", **big},
            {"op": "put", "name": "sky-2", "width": 1024, "height": 1024},
            {"op": "put", "name": "b", "width": 2048, "height": 1536},
            {"op": "fill", "name": "b", "colour": "#000000"},
            {"op": "delete", "name": "b"},
            {"op": "put", "name": "sky-2", **big},
            {"op": "delete", "name": "sky-2"},
            {"op": "get", "name": "sky-2", "x": 0, "y": 0},
            {"op": "put", "name": "a", "width": 3, "height": 2},
            {"op": "fill", "name": "a", "colour": "#abcdef"},
            {"op": "get", "name": "a", "x": 2, "y": 1},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_path_and_method(self) -> None:
        sut = Server("correct")
        try:
            for method, path in (
                ("GET", "/"),
                ("GET", "/canvases/a"),
                ("POST", "/canvases/a"),
                ("PUT", "/canvases/a/fill"),
                ("GET", "/canvases/a/pixels/-1/0"),
            ):
                with self.subTest(method=method, path=path):
                    conn = http.client.HTTPConnection("127.0.0.1", sut.port, timeout=5)
                    conn.request(method, path)
                    resp = conn.getresponse()
                    self.assertEqual((resp.status, json.loads(resp.read())), (404, {"error": "not_found"}))
                    conn.close()
            self.assertEqual(sut.analytics.log, [])
        finally:
            sut.close()

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus"], cwd=HERE, capture_output=True
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
