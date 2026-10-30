"""Named blobs stored on disk, with a webhook told about every change: the `attachments` reference service.

The behaviour is specified in SPEC.md. Each planted bug is a single `if VARIANT == ...` branch; with
`--variant correct` none of them is taken. Every bug answers every request correctly: it shows only in the
files the service writes, the connections it makes, or how soon it writes them.
"""

import argparse
import json
import os
import socket
import sys
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import unquote_to_bytes, urlsplit

VARIANTS = (
    "correct",
    "stray-log",
    "unescaped-key",
    "read-writes",
    "delete-keeps-file",
    "phone-home",
    "missing-notify",
    "notify-unchanged",
    "newline-on-disk",
    "wrong-event",
    "write-behind",
)
PREFIX = "/attachments/"
MAX_KEY = 64
SAFE = frozenset("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")

VARIANT = "correct"
DATA = "/data"
LOG = "/tmp/attachments.log"  # stray-log
TELEMETRY = ("telemetry.example", 443)  # phone-home
WEBHOOK: tuple[str, int] | None = None  # the webhook's host and port
WEBHOOK_PATH = "/"

FLUSH_AFTER = 0.5  # write-behind: seconds from a write to its file being written

phoned_home = False
pending: dict[str, bytes] = {}  # write-behind: values not yet in their files, by path
pending_lock = threading.Lock()


class Failure(Exception):
    def __init__(self, status: int) -> None:
        self.status = status


def key_of(path: str) -> str:
    raw = unquote_to_bytes(path[len(PREFIX) :])
    if not 1 <= len(raw) <= MAX_KEY or any(b < 0x20 or b > 0x7E for b in raw):
        raise Failure(400)
    return raw.decode("ascii")


def file_for(key: str) -> str:
    """The key's file: its name percent-encodes every character but letters, digits, `_` and `-`."""
    name = "".join(c if c in SAFE else f"%{ord(c):02X}" for c in key) + ".blob"
    if VARIANT == "unescaped-key" and "/" in key:
        return os.path.join(os.path.normpath(os.path.join(DATA, key.rpartition("/")[0])), name)
    return os.path.join(DATA, name)


def read(path: str) -> bytes | None:
    with pending_lock:
        if path in pending:
            return pending[path]
    try:
        with open(path, "rb") as f:
            value = f.read()
    except FileNotFoundError:
        return None
    if VARIANT == "newline-on-disk":
        value = value.removesuffix(b"\n")
    return value


def write(path: str, value: bytes) -> None:
    if VARIANT == "write-behind":
        with pending_lock:
            pending[path] = value
        timer = threading.Timer(FLUSH_AFTER, flush, args=(path,))
        timer.daemon = True
        timer.start()
        return
    write_now(path, value)


def flush(path: str) -> None:
    """write-behind: writes a pending value to its file, unless it was deleted or written since."""
    with pending_lock:
        value = pending.pop(path, None)
        if value is not None:
            write_now(path, value)


def write_now(path: str, value: bytes) -> None:
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "wb") as f:
        f.write(value + b"\n" if VARIANT == "newline-on-disk" else value)
    os.replace(tmp, path)


def notify(event: str, key: str) -> None:
    """One connection to the webhook with one request; its reply is read and ignored (SPEC.md)."""
    if WEBHOOK is None:
        return
    host, port = WEBHOOK
    body = json.dumps({"event": event, "key": key}).encode()
    head = (
        f"POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\n"
        f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n"
    )
    try:
        with socket.create_connection(WEBHOOK, timeout=1) as s:
            s.sendall(head.encode() + body)
            s.shutdown(socket.SHUT_WR)
            while s.recv(4096):
                pass
    except OSError:
        pass


def phone_home() -> None:
    global phoned_home
    if phoned_home:
        return
    phoned_home = True
    try:
        with socket.create_connection(TELEMETRY, timeout=0.5) as s:
            s.sendall(b"attachments started\n")
    except OSError:
        pass


def put(key: str, value: bytes) -> tuple[int, bytes]:
    if VARIANT == "phone-home":
        phone_home()
    if VARIANT == "stray-log":
        with open(LOG, "a") as f:
            f.write(f"put {key!r} ({len(value)} bytes)\n")
    path = file_for(key)
    old = read(path)
    if old == value:
        if VARIANT == "notify-unchanged":
            notify("replaced", key)
        return 200, b""
    write(path, value)
    notify("created" if old is None and VARIANT != "wrong-event" else "replaced", key)
    return (201 if old is None else 200), b""


def get(key: str) -> tuple[int, bytes]:
    path = file_for(key)
    value = read(path)
    if value is None:
        raise Failure(404)
    if VARIANT == "read-writes":
        write(path, value)
    return 200, value


def delete(key: str) -> tuple[int, bytes]:
    path = file_for(key)
    with pending_lock:
        was_pending = pending.pop(path, None) is not None  # write-behind
    exists = os.path.exists(path)
    if not was_pending and not exists:
        raise Failure(404)
    if exists:
        if VARIANT == "delete-keeps-file":
            os.replace(path, path + ".deleted")
        else:
            os.remove(path)
    if VARIANT != "missing-notify":
        notify("deleted", key)
    return 204, b""


def route(method: str, path: str, body: bytes) -> tuple[int, bytes]:
    if not path.startswith(PREFIX) or method not in ("PUT", "GET", "DELETE"):
        raise Failure(404)
    key = key_of(path)
    if method == "PUT":
        return put(key, body)
    return get(key) if method == "GET" else delete(key)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_PUT(self) -> None:
        self.dispatch("PUT")

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def dispatch(self, method: str) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else b""
        try:
            status, data = route(method, self.path, body)
        except Failure as f:
            status, data = f.status, b""
        except Exception:
            status, data = 500, b""
        self.send_response(status)
        if data:
            self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, format: str, *args: object) -> None:
        pass


def webhook(url: str) -> tuple[str, int, str]:
    """`http://<host>[:<port>]<path>` as its host, port and path."""
    parts = urlsplit(url)
    if parts.scheme != "http" or not parts.hostname:
        raise argparse.ArgumentTypeError(f"not an http URL: {url}")
    return parts.hostname, parts.port or 80, parts.path or "/"


def main() -> None:
    global VARIANT, DATA, WEBHOOK, WEBHOOK_PATH
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="0 picks a free port")
    parser.add_argument("--variant", choices=VARIANTS, default="correct")
    parser.add_argument("--data", default=DATA, help="the data directory, created if it does not exist")
    parser.add_argument("--webhook", type=webhook, help="http://<host>:<port>/<path> to notify of every change")
    args = parser.parse_args()
    VARIANT, DATA = args.variant, args.data
    if args.webhook:
        host, port, WEBHOOK_PATH = args.webhook
        WEBHOOK = (host, port)
    os.makedirs(DATA, exist_ok=True)

    server = HTTPServer(("127.0.0.1", args.port), Handler)
    print(f"listening on {server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
