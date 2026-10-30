"""Checks the attachments corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the outcome that expected.json records.

An outcome includes the request's effects, which this check observes without a VM. The server runs in this
process with its paths moved into a temporary directory that stands for `/`: the data directory is
`<root>/data` and stray-log's file is `<root>/tmp/attachments.log`. Files are compared before and after each
step. The webhook is a local listener that records each request's method, path and JSON body and answers
`204`; phone-home's destination is one too, reported under the name the service looked up. Notifications are
sent before the response (SPEC.md), and the service waits for the webhook's answer, so every connection is
recorded by the time the step's response arrives.

A file may be written after the response, within 100 ms of the request (SPEC.md). After the response, the
check looks at the files again until they have changed as the model expects, or a second has passed, and
records when each change was first seen, from the moment the request started to be sent.
"""

import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from http.server import HTTPServer
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}

sys.path.insert(0, str(HERE))
import server  # noqa: E402

TELEMETRY = "{}:{}".format(*server.TELEMETRY)
FILE_MS = 100  # a file change may come after the response, but within this of the request
FILE_WAIT = 1.0  # seconds to wait for the expected file changes after the response


class Model:
    """The state SPEC.md describes, and the outcome it requires for each step."""

    def __init__(self) -> None:
        self.values: dict[str, str] = {}

    def expect(self, s: dict) -> dict:
        op, key = s["op"], s["key"]
        if not 1 <= len(key) <= server.MAX_KEY or any(not " " <= c <= "~" for c in key):
            return outcome(400)
        old = self.values.get(key)
        if op == "put":
            self.values[key] = s["value"]
            if old is None:
                return outcome(201, files=[change("created", s["value"])], connections=[event("created", key)])
            if old == s["value"]:
                return outcome(200)
            return outcome(200, files=[change("modified", s["value"])], connections=[event("replaced", key)])
        if old is None:
            return outcome(404)
        if op == "get":
            return outcome(200, body=old)
        if op == "delete":
            del self.values[key]
            return outcome(204, files=[change("deleted")], connections=[event("deleted", key)])
        raise ValueError(f"unknown op {op!r}")


def outcome(status: int, body: str = "", files: list | None = None, connections: list | None = None) -> dict:
    return {"status": status, "body": body, "files": files or [], "connections": connections or []}


def change(kind: str, contents: str | None = None, path: str = "/data/*") -> dict:
    """A file effect; `contents` is the file's text afterwards, left out for a deleted file."""
    effect = {"path": path, "change": kind}
    if contents is not None:
        effect["contents"] = contents
    return effect


def event(kind: str, key: str) -> dict:
    """The notification SPEC.md requires: one request to the webhook."""
    return {"to": "webhook", "method": "POST", "path": "/events", "body": {"event": kind, "key": key}}


class Listener:
    """A TCP endpoint that records each connection under `label`, reads until the service closes its side
    and answers `204`. For the webhook, it also records the HTTP request's method, path and JSON body."""

    def __init__(self, label: str, log: list[dict]) -> None:
        self.label, self.log = label, log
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
                self.log.append(self.record(data))
                try:
                    conn.sendall(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                except OSError:
                    pass

    def record(self, data: bytes) -> dict:
        if self.label != "webhook":
            return {"to": self.label}
        head, _, body = data.partition(b"\r\n\r\n")
        method, path, _ = head.split(b"\r\n", 1)[0].decode().split(" ", 2)
        return {"to": self.label, "method": method, "path": path, "body": json.loads(body)}

    def close(self) -> None:
        self.socket.close()
        self.thread.join(timeout=5)


class Server:
    """The service in this process, on a free port, with its filesystem under a temporary root."""

    def __init__(self, variant: str) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        (self.root / "data").mkdir()
        (self.root / "tmp").mkdir()
        self.connections: list[dict] = []
        self.webhook = Listener("webhook", self.connections)
        self.telemetry = Listener(TELEMETRY, self.connections)
        self.saved = (server.DATA, server.LOG, server.TELEMETRY, server.WEBHOOK_PATH)
        server.VARIANT = variant
        server.DATA = str(self.root / "data")
        server.LOG = str(self.root / "tmp" / "attachments.log")
        server.TELEMETRY = self.telemetry.address
        server.WEBHOOK = self.webhook.address
        server.WEBHOOK_PATH = "/events"
        server.phoned_home = False
        server.pending.clear()
        self.http = HTTPServer(("127.0.0.1", 0), server.Handler)
        self.port = self.http.server_address[1]
        self.thread = threading.Thread(target=self.http.serve_forever, daemon=True)
        self.thread.start()

    def files(self) -> dict[str, tuple[int, int, int, str]]:
        """Every file under the root, by its path as the service sees it, with what tells a change."""
        found = {}
        for dirpath, _, names in os.walk(self.root):
            for name in names:
                full = Path(dirpath) / name
                st = full.stat()
                path = "/" + full.relative_to(self.root).as_posix()
                found[path] = (st.st_ino, st.st_mtime_ns, st.st_size, full.read_bytes().decode())
        return found

    def changes(self, before: dict) -> list[dict]:
        """The file effects since `before`, as expected.json writes them, sorted."""
        after = self.files()
        files = [change("created", after[p][3], p) for p in after.keys() - before.keys()]
        files += [change("deleted", None, p) for p in before.keys() - after.keys()]
        files += [
            change("modified", after[p][3], p) for p in after.keys() & before.keys() if after[p] != before[p]
        ]
        return sorted(({**f, "path": named(f["path"])} for f in files), key=sort_key)

    def step(self, s: dict, files: list[dict] | None = None) -> tuple[dict, list[float]]:
        """The outcome, and when each file effect was first seen in milliseconds. Waits after the response
        until the files have changed as `files` says, or FILE_WAIT has passed; without `files`, does not
        wait."""
        op = s["op"]
        method = {"put": "PUT", "get": "GET", "delete": "DELETE"}[op]
        body = s["value"].encode() if op == "put" else None
        before, seen = self.files(), len(self.connections)
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            start = time.perf_counter()
            conn.request(method, "/attachments/" + quote(s["key"], safe=""), body=body)
            resp = conn.getresponse()
            status, raw = resp.status, resp.read()
        finally:
            conn.close()
        first_seen: dict[str, float] = {}
        deadline = time.perf_counter() + FILE_WAIT
        while True:
            now, observed = time.perf_counter(), self.changes(before)
            for f in observed:
                first_seen.setdefault(json.dumps(f, sort_keys=True), (now - start) * 1000)
            if files is None or observed == files or now > deadline:
                break
            time.sleep(0.005)
        times = [first_seen[json.dumps(f, sort_keys=True)] for f in observed]
        return outcome(status, raw.decode(), observed, self.connections[seen:]), times

    def close(self) -> None:
        self.http.shutdown()
        self.http.server_close()
        self.thread.join(timeout=5)
        self.webhook.close()
        self.telemetry.close()
        with server.pending_lock:
            server.pending.clear()
        server.DATA, server.LOG, server.TELEMETRY, server.WEBHOOK_PATH = self.saved
        self.tmp.cleanup()


def named(path: str) -> str:
    """A path as expected.json writes it: in the data directory, `*` for the name the service chose."""
    if path.startswith("/data/"):
        return path.rpartition("/")[0] + "/*"
    return path


def sort_key(f: dict) -> tuple[str, str]:
    return f["path"], f["change"]


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None.

    When a file change came later than SPEC.md allows, `expected` gives the bound on it as
    `{"at_most": <ms>}` and `observed` the time it was first seen as `{"measured": <ms>}`."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            expected = model.expect(s)
            observed, times = sut.step(s, expected["files"])
            if observed != expected:
                return i, expected, observed
            for k, ms in enumerate(times):
                if ms > FILE_MS:
                    return i, with_file_time(expected, k, {"at_most": FILE_MS}), with_file_time(
                        observed, k, {"measured": ms}
                    )
        return None
    finally:
        sut.close()


def with_file_time(o: dict, k: int, elapsed: dict) -> dict:
    files = [dict(f) for f in o["files"]]
    files[k]["elapsed_ms"] = elapsed
    return {**o, "files": files}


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


def responses_only(case: list[dict], variant: str) -> tuple[int, dict, dict] | None:
    """As `replay`, comparing only status and body."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            (observed, _), expected = sut.step(s), model.expect(s)
            if (observed["status"], observed["body"]) != (expected["status"], expected["body"]):
                return i, expected, observed
        return None
    finally:
        sut.close()


class AttachmentsCorpusTest(unittest.TestCase):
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
        """Only effects tell a bug variant from the correct one (SPEC.md)."""
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                self.assertIsNone(responses_only(bug["minimal_case"], name))

    def test_errors_replace_and_delete_on_the_correct_variant(self) -> None:
        """Paths the minimal cases do not cover, against the correct variant."""
        case = [
            {"op": "get", "key": "a"},
            {"op": "delete", "key": "a"},
            {"op": "put", "key": "", "value": "x"},
            {"op": "put", "key": "k" * (server.MAX_KEY + 1), "value": "x"},
            {"op": "put", "key": "é", "value": "x"},
            {"op": "put", "key": "../a/./b", "value": "one"},
            {"op": "put", "key": "k" * server.MAX_KEY, "value": ""},
            {"op": "put", "key": "../a/./b", "value": "two"},
            {"op": "get", "key": "../a/./b"},
            {"op": "put", "key": ".", "value": "dot"},
            {"op": "get", "key": "."},
            {"op": "delete", "key": "../a/./b"},
            {"op": "get", "key": "../a/./b"},
            {"op": "delete", "key": "../a/./b"},
            {"op": "put", "key": "../a/./b", "value": "three"},
            {"op": "get", "key": "k" * server.MAX_KEY},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_path_and_method(self) -> None:
        sut = Server("correct")
        try:
            for method, path in (("GET", "/"), ("GET", "/attachment/a"), ("POST", "/attachments/a")):
                with self.subTest(method=method, path=path):
                    conn = http.client.HTTPConnection("127.0.0.1", sut.port, timeout=5)
                    conn.request(method, path)
                    resp = conn.getresponse()
                    self.assertEqual((resp.status, resp.read()), (404, b""))
                    conn.close()
            self.assertEqual(sut.files(), {})
            self.assertEqual(sut.connections, [])
        finally:
            sut.close()

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(
            [sys.executable, "server.py", "--variant", "bogus"], cwd=HERE, capture_output=True
        )
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
