"""In-memory key-value store over HTTP: the `kv-store` reference service.

The behaviour is specified in SPEC.md. Each planted bug is a single `if VARIANT == ...` branch; with
`--variant correct` none of them is taken.
"""

import argparse
import re
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

VARIANTS = (
    "correct",
    "empty-value-crash",
    "delete-noop",
    "stale-overwrite",
    "size-overcount",
    # Not in expected.json: an experiment in checking how time grows with the data (scripts/measure-growth.sh).
    "scan-get",
)
KEY = re.compile(r"[A-Za-z0-9_-]{1,64}")

VARIANT = "correct"
store: dict[str, str] = {}
size = 0


class BadRequest(Exception):
    pass


def put(key: str, value: str) -> tuple[int, str]:
    global size
    if VARIANT == "empty-value-crash" and value == "":
        raise ValueError("empty value")
    if key in store:
        if VARIANT == "size-overcount":
            size += 1
        if VARIANT != "stale-overwrite":
            store[key] = value
        return 200, ""
    store[key] = value
    size += 1
    return 201, ""


def get(key: str) -> tuple[int, str]:
    if VARIANT == "scan-get":
        for k, v in store.items():
            if k == key:
                return 200, v
        return 404, ""
    if key not in store:
        return 404, ""
    return 200, store[key]


def delete(key: str) -> tuple[int, str]:
    global size
    if key not in store:
        return 404, ""
    if VARIANT != "delete-noop":
        del store[key]
    size -= 1
    return 204, ""


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_PUT(self) -> None:
        self.dispatch("PUT")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def dispatch(self, method: str) -> None:
        try:
            status, body = self.route(method)
        except BadRequest:
            status, body = 400, ""
        except Exception:
            status, body = 500, ""
        self.respond(status, body)

    def route(self, method: str) -> tuple[int, str]:
        body = self.read_body()
        if self.path == "/size":
            return (200, str(size)) if method == "GET" else (405, "")
        if not self.path.startswith("/kv/"):
            return 404, ""
        key = self.path[len("/kv/") :]
        if not KEY.fullmatch(key):
            raise BadRequest
        if method == "PUT":
            return put(key, body)
        if method == "GET":
            return get(key)
        return delete(key)

    def read_body(self) -> str:
        length = int(self.headers.get("Content-Length") or 0)
        try:
            return self.rfile.read(length).decode("utf-8")
        except UnicodeDecodeError:
            raise BadRequest

    def respond(self, status: int, body: str) -> None:
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, format: str, *args: object) -> None:
        pass


def main() -> None:
    global VARIANT
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="0 picks a free port")
    parser.add_argument("--variant", choices=VARIANTS, default="correct")
    args = parser.parse_args()
    VARIANT = args.variant

    server = HTTPServer(("127.0.0.1", args.port), Handler)
    print(f"listening on {server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
