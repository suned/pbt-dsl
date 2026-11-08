"""Checks the notes corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and a fresh table, and compared step
by step with a small model of SPEC.md. The correct variant must agree with the model on every case; each
bug variant must first disagree at the step and with the outcome that expected.json records.

DynamoDB is DynamoDB Local, the host build that devbox installs, started once for the whole check and run
in memory. Each replay creates its own table with `setup/create.sh`, which names it as a deployment would,
so replays never see each other's items. The service reaches DynamoDB through a proxy in this process,
which passes every call on unless the step says otherwise. It stands in for the network between the
service and the table, which the framework controls (ADR 0045), and makes the faults a local DynamoDB
never shows.

Steps:

- `{"op": "create", "user": <u>, "id": <id>, "text": <t>}`, or with `"body"` in place of `"id"` and `"text"`;
- `{"op": "import", "user": <u>, "notes": [{"id": <id>, "text": <t>}, ...]}`, or with `"body"` in place of
  `"notes"`;
- `{"op": "get", "user": <u>, "id": <id>}` and `{"op": "list", "user": <u>}`;
- `{"op": "write_elsewhere", "user": <u>, "id": <id>, "text": <t>}`: another service puts a note in the
  table, with only the user, the id and the text, straight to DynamoDB.

A `"user"` of `null` sends no `X-User`. A step to the service may say how DynamoDB answers the service's
calls during it, in order, `"dynamodb": [<answer>, ...]`: `pass`; `throttle`, answered
`ThrottlingException` without being passed on; or `unprocessed`, for a BatchWriteItem, whose last item is
held back and answered as unprocessed while the others are passed on. Calls past the end of the list are
passed on.
"""

import http.client
import json
import os
import re
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import unittest
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import quote

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
SERVER = (HERE / "server.js").read_text()
VARIANTS = re.findall(r'^  "([a-z-]+)",$', SERVER.split("export const VARIANTS = [")[1].split("];")[0], re.M)

PAGE_SIZE = 2
USER = re.compile(r"[A-Za-z0-9_-]{1,32}")
ID = re.compile(r"[A-Za-z0-9_-]{1,64}")
CREDENTIALS = {"AWS_ACCESS_KEY_ID": "test", "AWS_SECRET_ACCESS_KEY": "test", "AWS_REGION": "eu-west-1"}
# Any well-formed signature: DynamoDB Local requires one, and checks none.
AUTHORIZATION = ("AWS4-HMAC-SHA256 Credential=test/20300101/eu-west-1/dynamodb/aws4_request, "
                 "SignedHeaders=host, Signature=0")

dynamodb_port = 0
dynamodb_proc: subprocess.Popen | None = None
dynamodb_dir: tempfile.TemporaryDirectory | None = None


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(port: int, proc: subprocess.Popen, seconds: float) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"exited with {proc.returncode} before listening on {port}")
        try:
            socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
            return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError(f"nothing listening on {port} after {seconds}s")


def setUpModule() -> None:
    global dynamodb_port, dynamodb_proc, dynamodb_dir
    if shutil.which("dynamodb-local") is None:
        raise RuntimeError("dynamodb-local is not on PATH: run the check with `devbox run`")
    dynamodb_port = free_port()
    # It writes a file of metadata where it starts. Without -disableTelemetry it reports to AWS at start,
    # and fails where it cannot reach it.
    dynamodb_dir = tempfile.TemporaryDirectory()
    dynamodb_proc = subprocess.Popen(
        ["dynamodb-local", "-inMemory", "-disableTelemetry", "-port", str(dynamodb_port)],
        cwd=dynamodb_dir.name, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    wait_for(dynamodb_port, dynamodb_proc, 60)


def tearDownModule() -> None:
    if dynamodb_proc is not None:
        dynamodb_proc.terminate()
        dynamodb_proc.wait(timeout=10)
    if dynamodb_dir is not None:
        dynamodb_dir.cleanup()


def create_table() -> str:
    """Runs the setup, as the framework would before the service starts, and returns its output."""
    with tempfile.TemporaryDirectory() as tmp:
        outputs = Path(tmp) / "outputs.json"
        subprocess.run([str(HERE / "setup" / "create.sh"), f"http://127.0.0.1:{dynamodb_port}"],
                       env={**os.environ, **CREDENTIALS, "PBT_OUTPUTS": str(outputs)}, check=True, timeout=60)
        return json.loads(outputs.read_text())["table"]


def dynamodb(target: str, body: dict) -> tuple[int, bytes]:
    """Sends one call straight to DynamoDB Local."""
    conn = http.client.HTTPConnection("127.0.0.1", dynamodb_port, timeout=10)
    try:
        conn.request("POST", "/", body=json.dumps(body), headers={
            "X-Amz-Target": f"DynamoDB_20120810.{target}",
            "Content-Type": "application/x-amz-json-1.0",
            "Authorization": AUTHORIZATION,
        })
        resp = conn.getresponse()
        raw = resp.read()
        return resp.status, raw
    finally:
        conn.close()


class Network:
    """The network from the service to DynamoDB, answering each call as the current step says."""

    def __init__(self) -> None:
        self.answers: list[str] = []
        network = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self) -> None:
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)))
                target = self.headers.get("X-Amz-Target", "").split(".")[-1]
                answer = network.answers.pop(0) if network.answers else "pass"
                if answer == "throttle":
                    self.reply(400, {"__type": "com.amazonaws.dynamodb.v20120810#ThrottlingException",
                                     "message": "Rate of requests exceeds the allowed throughput."})
                    return
                held = {}
                if answer == "unprocessed" and target == "BatchWriteItem":
                    (table, requests), = body["RequestItems"].items()
                    held = {table: requests[-1:]}
                    body = {**body, "RequestItems": {table: requests[:-1]}}
                if answer == "unprocessed" and not next(iter(body["RequestItems"].values())):
                    self.reply(200, {"UnprocessedItems": held})
                    return
                status, raw = dynamodb(target, body)
                result = json.loads(raw)
                if held and status == 200:
                    result["UnprocessedItems"] = held
                self.reply(status, result)

            def reply(self, status: int, result: dict) -> None:
                raw = json.dumps(result).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/x-amz-json-1.0")
                self.send_header("x-amz-crc32", str(zlib.crc32(raw)))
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


class Notes:
    """The service on a free port, with its own table, reaching DynamoDB through the network."""

    def __init__(self, variant: str) -> None:
        self.table = create_table()
        self.network = Network()
        env = {**os.environ, **CREDENTIALS, "AWS_ENDPOINT_URL": f"http://127.0.0.1:{self.network.port}",
               "NOTES_TABLE": self.table, "PAGE_SIZE": str(PAGE_SIZE)}
        self.proc = subprocess.Popen(["node", "server.js", "--port", "0", "--variant", variant], cwd=HERE, env=env,
                                     stdout=subprocess.PIPE, text=True)
        line = self.proc.stdout.readline()
        if not line.startswith("listening on "):
            self.close()
            raise RuntimeError(f"unexpected first line: {line!r}")
        self.port = int(line.split()[-1])

    def request(self, method: str, path: str, user: str | None, body: object = None) -> dict:
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        try:
            headers = {"Content-Type": "application/json"}
            if user is not None:
                headers["X-User"] = user
            conn.request(method, path, body=None if body is None else json.dumps(body), headers=headers)
            resp = conn.getresponse()
            raw = resp.read()
            return {"status": resp.status, "body": json.loads(raw) if raw else None}
        finally:
            conn.close()

    def step(self, s: dict) -> dict:
        op, user = s["op"], s.get("user")
        if op == "write_elsewhere":
            item = {"user": {"S": user}, "id": {"S": s["id"]}, "text": {"S": s["text"]}}
            status, raw = dynamodb("PutItem", {"TableName": self.table, "Item": item})
            return {"status": status, "body": json.loads(raw)}
        self.network.answers = list(s.get("dynamodb", []))
        try:
            if op == "create":
                return self.request("POST", "/notes", user, s.get("body", {"id": s.get("id"), "text": s.get("text")}))
            if op == "import":
                return self.request("POST", "/notes/import", user, s.get("body", {"notes": s.get("notes")}))
            if op == "get":
                return self.request("GET", f"/notes/{quote(s['id'], safe='')}", user)
            if op == "list":
                return self.request("GET", "/notes", user)
            raise ValueError(f"unknown op {op!r}")
        finally:
            self.network.answers = []

    def close(self) -> None:
        self.proc.terminate()
        self.proc.wait(timeout=5)
        self.proc.stdout.close()
        self.network.close()


def outcome(status: int, body: object) -> dict:
    return {"status": status, "body": body}


def parse_note(v: object) -> dict | None:
    if not (isinstance(v, dict) and set(v) == {"id", "text"}):
        return None
    if not (isinstance(v["id"], str) and ID.fullmatch(v["id"]) and isinstance(v["text"], str)
            and len(v["text"]) <= 1000):
        return None
    return {"id": v["id"], "text": v["text"]}


class Model:
    """The notes SPEC.md describes, and the response it requires for each step."""

    def __init__(self) -> None:
        self.notes: dict[str, dict[str, str]] = {}  # by user, then by id: the text

    def expect(self, s: dict) -> dict:
        op, user = s["op"], s.get("user")
        if op == "write_elsewhere":
            self.notes.setdefault(user, {})[s["id"]] = s["text"]
            return outcome(200, {})
        if not (isinstance(user, str) and USER.fullmatch(user)):
            return outcome(401, {"error": "unauthorized"})
        mine = self.notes.setdefault(user, {})
        if op == "create":
            note = parse_note(s.get("body", {"id": s.get("id"), "text": s.get("text")}))
            if note is None:
                return outcome(400, {"error": "invalid_note"})
            if "throttle" in s.get("dynamodb", []):
                return outcome(503, {"error": "unavailable"})
            if note["id"] in mine:
                return outcome(409, {"error": "exists"})
            mine[note["id"]] = note["text"]
            return outcome(201, note)
        if op == "import":
            body = s.get("body", {"notes": s.get("notes")})
            notes = body.get("notes") if isinstance(body, dict) and set(body) == {"notes"} else None
            parsed = [parse_note(n) for n in notes] if isinstance(notes, list) else [None]
            if (not 1 <= len(parsed) <= 25 or None in parsed
                    or len({n["id"] for n in parsed}) != len(parsed)):
                return outcome(400, {"error": "invalid_import"})
            if "throttle" in s.get("dynamodb", []):
                return outcome(503, {"error": "unavailable"})
            for n in parsed:
                mine[n["id"]] = n["text"]
            return outcome(200, {"imported": len(parsed)})
        if op == "get":
            if s["id"] not in mine:
                return outcome(404, {"error": "not_found"})
            return outcome(200, {"id": s["id"], "text": mine[s["id"]]})
        if op == "list":
            if "throttle" in s.get("dynamodb", []):
                return outcome(503, {"error": "unavailable"})
            return outcome(200, {"notes": [{"id": i, "text": mine[i]} for i in sorted(mine)]})
        raise ValueError(f"unknown op {op!r}")


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None."""
    notes = Notes(variant)
    model = Model()
    try:
        for i, s in enumerate(case):
            observed = notes.step(s)
            expected = model.expect(s)
            if observed != expected:
                return i, expected, observed
        return None
    finally:
        notes.close()


class NotesCorpusTest(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(set(MANIFEST["variants"]), set(VARIANTS))

    def test_setup_names_the_table_as_a_deployment_would(self) -> None:
        names = {create_table() for _ in range(2)}
        self.assertEqual(len(names), 2)
        for name in names:
            self.assertRegex(name, r"^notes-[a-z0-9]{8}$")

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

    def test_paths_the_minimal_cases_do_not_cover(self) -> None:
        many = [{"id": f"n{i:02}", "text": "x"} for i in range(26)]
        case = [
            {"op": "list", "user": None},
            {"op": "create", "user": "bad user", "id": "a", "text": ""},
            {"op": "create", "user": "ada", "body": {"id": "a"}},
            {"op": "create", "user": "ada", "body": {"id": "a", "text": "", "extra": 1}},
            {"op": "create", "user": "ada", "id": "a b", "text": ""},
            {"op": "create", "user": "ada", "id": "a", "text": "x" * 1001},
            {"op": "create", "user": "ada", "id": "a", "text": 1},
            {"op": "create", "user": "ada", "id": "a", "text": "ä" * 1000},
            {"op": "create", "user": "ada", "id": "a", "text": "", "dynamodb": ["throttle"]},
            {"op": "get", "user": "ada", "id": "a"},
            {"op": "get", "user": "ada", "id": "missing"},
            {"op": "get", "user": "bob", "id": "a"},
            {"op": "create", "user": "bob", "id": "a", "text": "bob's"},
            {"op": "import", "user": "ada", "body": {"notes": []}},
            {"op": "import", "user": "ada", "notes": many},
            {"op": "import", "user": "ada", "notes": [{"id": "b", "text": ""}, {"id": "b", "text": "x"}]},
            {"op": "import", "user": "ada", "notes": [{"id": "b"}]},
            {"op": "import", "user": "ada", "body": {"notes": [], "extra": 1}},
            {"op": "import", "user": "ada", "notes": many[:25]},
            {"op": "import", "user": "ada", "notes": [{"id": "a", "text": "replaced"}, {"id": "z", "text": ""}],
             "dynamodb": ["unprocessed"]},
            {"op": "import", "user": "ada", "notes": [{"id": "y", "text": ""}], "dynamodb": ["unprocessed"]},
            {"op": "import", "user": "ada", "notes": [{"id": "x", "text": ""}], "dynamodb": ["throttle"]},
            {"op": "list", "user": "ada"},
            {"op": "list", "user": "ada", "dynamodb": ["pass", "throttle"]},
            {"op": "list", "user": "bob"},
            {"op": "write_elsewhere", "user": "bob", "id": "b", "text": "elsewhere"},
            {"op": "create", "user": "bob", "id": "b", "text": ""},
            {"op": "get", "user": "bob", "id": "b"},
            {"op": "list", "user": "bob"},
            {"op": "list", "user": "cy"},
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(["node", "server.js", "--port", "0", "--variant", "bogus"], cwd=HERE,
                                capture_output=True, timeout=10)
        self.assertNotEqual(result.returncode, 0)

    def test_service_does_not_start_without_its_table(self) -> None:
        env = {**os.environ, **CREDENTIALS, "AWS_ENDPOINT_URL": f"http://127.0.0.1:{dynamodb_port}",
               "NOTES_TABLE": "notes-missing0", "PAGE_SIZE": str(PAGE_SIZE)}
        result = subprocess.run(["node", "server.js", "--port", "0"], cwd=HERE, env=env, capture_output=True,
                                timeout=20)
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
