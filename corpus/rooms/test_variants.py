"""Checks the rooms corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step, and with the outcome, that expected.json records.

A step's outcome is its response and the events it causes. `subscribe` opens a WebSocket of its own and
answers `{"subscription": "subscription#<n>"}`, numbered in the order subscriptions were accepted, or
`{"refused": <errors>}`; `unsubscribe` sends `complete` and keeps the WebSocket open, and answers `{}`.
Every other op sends one GraphQL operation as the step's `viewer`. After each step, every open WebSocket is
read for EVENT_WAIT, and what arrived is the step's `events`: a list per subscription of `{"data": …}` for
each `next`, and `"complete"`.

Steps name rooms, messages and subscriptions by the step that created them: `"room#0"` is the room of the
first `create_room`, `"message#0"` the message of the first `post`, and `"subscription#0"` the first
subscription accepted. Other text is an id as it is, such as `"none"`. The model takes a created id from
the response, if it is one the service has not returned before, and expects "new" otherwise. An error is
compared by its `path` and `extensions` only.
"""

import http.client
import json
import os
import re
import socket
import struct
import subprocess
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
SERVER = (HERE / "server.js").read_text()
VARIANTS = re.findall(r'^  "([a-z-]+)",$', SERVER.split("export const VARIANTS = [")[1].split("];")[0], re.M)

# How long to read open WebSockets after each step: SPEC.md's bounds, with room to spare.
EVENT_WAIT = 0.2

OPERATIONS = {
    "create_room": ("mutation($name: String!) { createRoom(name: $name) { id name } }", ["name"]),
    "get_room": ("query($room: ID!) { room(id: $room) { id } }", ["room"]),
    "post": ("mutation($room: ID!, $text: String!) { post(room: $room, text: $text) { id text } }", ["room", "text"]),
    "edit": (
        "mutation($message: ID!, $text: String!) { edit(message: $message, text: $text) { id text } }",
        ["message", "text"],
    ),
    "delete_room": ("mutation($room: ID!) { deleteRoom(room: $room) }", ["room"]),
}
SUBSCRIBE = "subscription($room: ID!) { messageChanged(room: $room) { id text } }"


def error(code: str, *path: str) -> dict:
    return {"path": list(path), "extensions": {"code": code}}


def normalise(errors: list) -> list:
    """Keeps only the parts of each error that SPEC.md specifies."""
    return [{k: e[k] for k in ("path", "extensions") if k in e} for e in errors]


def ok(data: dict) -> dict:
    return {"status": 200, "body": {"data": data}}


def refused(field: str, code: str) -> dict:
    return {"status": 200, "body": {"data": None, "errors": [error(code, field)]}}


def is_text(v: str, longest: int) -> bool:
    return 1 <= len(v) <= longest


class Model:
    """The state SPEC.md describes, and the outcome it requires for each step."""

    def __init__(self) -> None:
        self.rooms: dict[str, str] = {}  # id -> owner
        self.messages: dict[str, str] = {}  # id -> room
        self.listening: dict[str, str] = {}  # subscription -> room
        self.created: dict[str, list[str]] = {"room": [], "message": []}
        self.issued: set[str] = set()
        self.subscriptions = 0

    def id(self, kind: str, ref: str) -> str:
        if ref.startswith(f"{kind}#"):
            return self.created[kind][int(ref.split("#")[1])]
        return ref

    def owns(self, viewer: str, room: str) -> bool:
        return self.rooms.get(room) == viewer

    def created_id(self, kind: str, observed: dict, field: str) -> str | None:
        """The id the service gave a new room or message, if it is a new one; it is recorded."""
        try:
            id = observed["response"]["body"]["data"][field]["id"]
        except (KeyError, TypeError):
            return None
        if not isinstance(id, str) or id in self.issued:
            return None
        self.issued.add(id)
        self.created[kind].append(id)
        return id

    def heard(self, room: str, event: object) -> dict:
        return {s: [event] for s, r in self.listening.items() if r == room}

    def expect(self, s: dict, observed: dict) -> dict:
        """The outcome SPEC.md requires of step `s`, using the ids `observed` gave new rooms and messages."""
        op, viewer = s["op"], s.get("viewer")
        if op == "create_room":
            if not is_text(s["name"], 50):
                return {"response": refused("createRoom", "BAD_USER_INPUT"), "events": {}}
            id = self.created_id("room", observed, "createRoom")
            if id is not None:
                self.rooms[id] = viewer
            return {"response": ok({"createRoom": {"id": id or "new", "name": s["name"]}}), "events": {}}
        if op == "get_room":
            room = self.id("room", s["room"])
            return {"response": ok({"room": {"id": room} if self.owns(viewer, room) else None}), "events": {}}
        if op == "post":
            room = self.id("room", s["room"])
            if not self.owns(viewer, room):
                return {"response": refused("post", "NOT_FOUND"), "events": {}}
            if not is_text(s["text"], 100):
                return {"response": refused("post", "BAD_USER_INPUT"), "events": {}}
            id = self.created_id("message", observed, "post")
            if id is not None:
                self.messages[id] = room
            message = {"id": id or "new", "text": s["text"]}
            return {"response": ok({"post": message}), "events": self.heard(room, {"data": {"messageChanged": message}})}
        if op == "edit":
            id = self.id("message", s["message"])
            room = self.messages.get(id)
            if room is None or not self.owns(viewer, room):
                return {"response": refused("edit", "NOT_FOUND"), "events": {}}
            if not is_text(s["text"], 100):
                return {"response": refused("edit", "BAD_USER_INPUT"), "events": {}}
            message = {"id": id, "text": s["text"]}
            return {"response": ok({"edit": message}), "events": self.heard(room, {"data": {"messageChanged": message}})}
        if op == "delete_room":
            room = self.id("room", s["room"])
            if not self.owns(viewer, room):
                return {"response": ok({"deleteRoom": False}), "events": {}}
            del self.rooms[room]
            self.messages = {m: r for m, r in self.messages.items() if r != room}
            events = self.heard(room, "complete")
            self.listening = {k: r for k, r in self.listening.items() if r != room}
            return {"response": ok({"deleteRoom": True}), "events": events}
        if op == "subscribe":
            room = self.id("room", s["room"])
            if not self.owns(viewer, room):
                return {"response": {"refused": [error("NOT_FOUND", "messageChanged")]}, "events": {}}
            handle = f"subscription#{self.subscriptions}"
            self.subscriptions += 1
            self.listening[handle] = room
            return {"response": {"subscription": handle}, "events": {}}
        if op == "unsubscribe":
            self.listening.pop(s["subscription"], None)
            return {"response": {}, "events": {}}
        raise ValueError(f"unknown op {op!r}")


class WebSocket:
    """A client of graphql-transport-ws, over the standard library."""

    def __init__(self, port: int, viewer: str, room: str) -> None:
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=5)
        key = "cGJ0LWRzbC13ZWJzb2NrZQ=="
        self.sock.sendall(
            (
                "GET /graphql HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n"
                "Sec-WebSocket-Protocol: graphql-transport-ws\r\n\r\n"
            ).encode()
        )
        self.buf = b""
        while b"\r\n\r\n" not in self.buf:
            self.buf += self.sock.recv(4096)
        head, self.buf = self.buf.split(b"\r\n\r\n", 1)
        if b" 101 " not in head.split(b"\r\n")[0]:
            raise RuntimeError(f"upgrade refused: {head!r}")
        self.send({"type": "connection_init", "payload": {"authorization": f"Bearer {viewer}"}})
        while (m := self.message(5)) is not None and m.get("type") != "connection_ack":
            pass
        self.send({"id": "1", "type": "subscribe", "payload": {"query": SUBSCRIBE, "variables": {"room": room}}})

    def send(self, message: dict) -> None:
        payload = json.dumps(message).encode()
        mask = os.urandom(4)
        n = len(payload)
        head = bytes([0x81]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n))
        self.sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def message(self, wait: float) -> dict | None:
        """The next message, or None if none comes within `wait` seconds or the WebSocket closed."""
        deadline = time.monotonic() + wait
        while True:
            frame = self.frame()
            if frame is not None:
                opcode, payload = frame
                if opcode == 1:
                    m = json.loads(payload)
                    if m.get("type") == "ping":
                        self.send({"type": "pong"})
                        continue
                    return m
                if opcode == 8:
                    return None
                continue
            left = deadline - time.monotonic()
            if left <= 0:
                return None
            self.sock.settimeout(left)
            try:
                data = self.sock.recv(65536)
            except (TimeoutError, socket.timeout):
                return None
            if not data:
                return None
            self.buf += data

    def frame(self) -> tuple[int, bytes] | None:
        b = self.buf
        if len(b) < 2:
            return None
        n, at = b[1] & 0x7F, 2
        if n == 126:
            if len(b) < 4:
                return None
            n, at = struct.unpack(">H", b[2:4])[0], 4
        elif n == 127:
            if len(b) < 10:
                return None
            n, at = struct.unpack(">Q", b[2:10])[0], 10
        if len(b) < at + n:
            return None
        self.buf = b[at + n :]
        return b[0] & 0x0F, b[at : at + n]

    def messages(self, wait: float) -> list[dict]:
        out = []
        deadline = time.monotonic() + wait
        while (left := deadline - time.monotonic()) > 0 and (m := self.message(left)) is not None:
            out.append(m)
        return out

    def close(self) -> None:
        self.sock.close()


class Server:
    def __init__(self, variant: str) -> None:
        argv = ["node", "server.js", "--port", "0", "--variant", variant]
        self.proc = subprocess.Popen(argv, cwd=HERE, stdout=subprocess.PIPE, text=True)
        line = self.proc.stdout.readline()
        if not line.startswith("listening on "):
            self.close()
            raise RuntimeError(f"server did not start: {line!r}")
        self.port = int(line.split()[-1])
        self.sockets: dict[str, WebSocket] = {}

    def request(self, s: dict, model: Model) -> dict:
        document, params = OPERATIONS[s["op"]]
        kinds = {"room": "room", "message": "message"}
        variables = {p: model.id(kinds[p], s[p]) if p in kinds else s[p] for p in params}
        headers = {"Content-Type": "application/json", "Authorization": f"Bearer {s['viewer']}"}
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request("POST", "/graphql", body=json.dumps({"query": document, "variables": variables}), headers=headers)
            resp = conn.getresponse()
            body = json.loads(resp.read())
            if "errors" in body:
                body["errors"] = normalise(body["errors"])
            return {"status": resp.status, "body": body}
        finally:
            conn.close()

    def step(self, s: dict, model: Model) -> dict:
        if s["op"] == "subscribe":
            ws = WebSocket(self.port, s["viewer"], model.id("room", s["room"]))
            got = ws.messages(EVENT_WAIT)
            if got and got[-1].get("type") in ("complete", "error"):
                errors = [e for m in got if m["type"] == "next" for e in m["payload"].get("errors", [])]
                errors += got[-1]["payload"] if got[-1]["type"] == "error" else []
                ws.close()
                response = {"refused": normalise(errors)}
            else:
                handle = f"subscription#{len(self.sockets)}"
                self.sockets[handle] = ws
                response = {"subscription": handle}
        elif s["op"] == "unsubscribe":
            self.sockets[s["subscription"]].send({"id": "1", "type": "complete"})
            response = {}
        else:
            response = self.request(s, model)
        events = {}
        for handle, ws in self.sockets.items():
            got = [
                {"data": m["payload"]["data"]} if m["type"] == "next" else m["type"]
                for m in ws.messages(EVENT_WAIT if not events else 0.01)
            ]
            if got:
                events[handle] = got
        return {"response": response, "events": events}

    def close(self) -> None:
        for ws in self.sockets.values():
            ws.close()
        self.proc.terminate()
        self.proc.wait(timeout=5)
        self.proc.stdout.close()


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            observed = sut.step(s, model)
            expected = model.expect(s, observed)
            if expected != observed:
                return i, expected, observed
        return None
    finally:
        sut.close()


def step(op: str, viewer: str | None = "ada", **args: object) -> dict:
    """A step; an integer room, message or subscription is the one created by that step of its kind."""
    for name in ("room", "message", "subscription"):
        if isinstance(args.get(name), int):
            args[name] = f"{name}#{args[name]}"
    s = {"op": op, **args}
    if viewer is not None:
        s["viewer"] = viewer
    return s


class RoomsCorpusTest(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(set(MANIFEST["variants"]), set(VARIANTS))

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

    def test_a_session_on_the_correct_variant(self) -> None:
        """Behaviour the minimal cases do not cover: two viewers, two rooms, refusals of each kind."""
        case = [
            step("create_room", name="mine"),
            step("create_room", "bob", name="theirs"),
            step("create_room", name=""),
            step("create_room", name="x" * 51),
            step("get_room", room=0),
            step("get_room", "bob", room=0),
            step("subscribe", room=0),
            step("subscribe", room=0),
            step("subscribe", "bob", room=0),
            step("subscribe", room="none"),
            step("subscribe", "bob", room=1),
            step("post", room=0, text="hello"),
            step("post", room=1, text="not mine"),
            step("post", "bob", room=1, text="t" * 100),
            step("post", room=0, text=""),
            step("post", room=0, text="t" * 101),
            step("edit", message=0, text="hi"),
            step("edit", "bob", message=0, text="no"),
            step("edit", message="none", text="x"),
            step("unsubscribe", None, subscription=0),
            step("post", room=0, text="again"),
            step("delete_room", "bob", room=0),
            step("delete_room", room=0),
            step("delete_room", room=0),
            step("post", room=0, text="gone"),
            step("edit", message=0, text="gone"),
            step("delete_room", "bob", room=1),
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(["node", "server.js", "--port", "0", "--variant", "bogus"], cwd=HERE, capture_output=True)
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
