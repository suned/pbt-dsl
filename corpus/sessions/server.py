"""Session tokens that expire, over HTTP with JSON bodies: the `sessions` reference service.

The behaviour is specified in SPEC.md. Each planted bug is a single `if VARIANT == ...` branch; with
`--variant correct` none of them is taken.
"""

import argparse
import json
import re
import secrets
import sys
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

VARIANTS = (
    "correct",
    "inclusive-expiry",
    "expired-refresh",
    "refresh-from-creation",
    "sliding-get",
)
SESSION = re.compile(r"/sessions/([A-Za-z0-9_-]+)")
REFRESH = re.compile(r"/sessions/([A-Za-z0-9_-]+)/refresh")
MAX_TTL = 86400

VARIANT = "correct"


class Session:
    def __init__(self, ttl: int, created: int) -> None:
        self.ttl, self.created, self.expires_at = ttl, created, created + ttl


sessions: dict[str, Session] = {}


class Failure(Exception):
    def __init__(self, status: int, code: str) -> None:
        self.status, self.code = status, code


def now() -> int:
    """The current time in whole seconds since the Unix epoch, from the wall clock."""
    return int(time.time())


def ttl(body: object) -> int:
    if not isinstance(body, dict) or "ttl" not in body:
        raise Failure(400, "invalid_request")
    n = body["ttl"]
    if not isinstance(n, int) or isinstance(n, bool):
        raise Failure(400, "invalid_request")
    if n < 1 or n > MAX_TTL:
        raise Failure(400, "invalid_ttl")
    return n


def session(token: str) -> Session:
    if token not in sessions:
        raise Failure(404, "not_found")
    return sessions[token]


def check_unexpired(s: Session) -> None:
    if now() > s.expires_at if VARIANT == "inclusive-expiry" else now() >= s.expires_at:
        raise Failure(401, "expired")


def create(body: object) -> tuple[int, object]:
    n = ttl(body)
    token = secrets.token_urlsafe(16)
    sessions[token] = s = Session(n, now())
    return 201, {"token": token, "expires_at": s.expires_at}


def get(token: str) -> tuple[int, object]:
    s = session(token)
    check_unexpired(s)
    if VARIANT == "sliding-get":
        s.expires_at = now() + s.ttl
    return 200, {"expires_at": s.expires_at}


def refresh(token: str) -> tuple[int, object]:
    s = session(token)
    if VARIANT != "expired-refresh":
        check_unexpired(s)
    if VARIANT == "refresh-from-creation":
        s.expires_at = s.created + s.ttl
    else:
        s.expires_at = now() + s.ttl
    return 200, {"expires_at": s.expires_at}


def delete(token: str) -> tuple[int, object]:
    session(token)
    del sessions[token]
    return 204, None


def route(method: str, path: str, body: object) -> tuple[int, object]:
    if path == "/sessions" and method == "POST":
        return create(body)
    if (m := SESSION.fullmatch(path)) and method in ("GET", "DELETE"):
        return get(m.group(1)) if method == "GET" else delete(m.group(1))
    if (m := REFRESH.fullmatch(path)) and method == "POST":
        return refresh(m.group(1))
    raise Failure(404, "not_found")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def dispatch(self, method: str) -> None:
        try:
            status, body = route(method, self.path, self.read_body())
        except Failure as f:
            status, body = f.status, {"error": f.code}
        except Exception:
            status, body = 500, {"error": "internal"}
        self.respond(status, body)

    def read_body(self) -> object:
        length = int(self.headers.get("Content-Length") or 0)
        if length == 0:
            return None
        try:
            return json.loads(self.rfile.read(length))
        except ValueError:
            return None

    def respond(self, status: int, body: object) -> None:
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(status)
        if body is not None:
            self.send_header("Content-Type", "application/json")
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
