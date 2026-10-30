"""Named canvases of pixels over HTTP with JSON bodies: the `canvases` reference service.

The behaviour is specified in SPEC.md. Each planted bug is a single `if VARIANT == ...` branch; with
`--variant correct` none of them is taken. Every bug answers every request correctly: it shows only in the
time a request takes, in the memory the service holds, or in how soon it reports to its analytics.
"""

import argparse
import json
import re
import socket
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import unquote, urlsplit

VARIANTS = (
    "correct",
    "slow-miss",
    "backtracking-name",
    "slow-fill",
    "undo-history",
    "delete-keeps-pixels",
    "batched-capture",
    "fill-copies",
)
CANVAS = re.compile(r"/canvases/([^/]*)")
FILL = re.compile(r"/canvases/([^/]*)/fill")
PIXEL = re.compile(r"/canvases/([^/]*)/pixels/([0-9]+)/([0-9]+)")
MAX_NAME = 64
MAX_SIDE = 2048
CAPACITY = 2048 * 2048  # pixels, of all canvases together
WHITE = b"\xff\xff\xff"

# Words of lowercase letters and digits separated by single dashes. backtracking-name checks the same
# language with a pattern whose nested repetition backtracks exponentially on a long word followed by a
# character outside it.
NAME = re.compile(r"[a-z0-9]+(-[a-z0-9]+)*")
NAME_BACKTRACKING = re.compile(r"([a-z0-9]+-?)*[a-z0-9]+")
COLOUR = re.compile(r"#[0-9a-f]{6}")
MISS_RETRIES = 5  # slow-miss
MISS_WAIT = 0.05  # slow-miss, seconds
FLUSH_AFTER = 0.25  # batched-capture: seconds from a batch's first event to sending it

VARIANT = "correct"
ANALYTICS: tuple[str, int] | None = None  # the analytics service's host and port
ANALYTICS_PATH = "/"
queued: list[dict] = []  # batched-capture
queue_lock = threading.Lock()


class Canvas:
    def __init__(self, width: int, height: int) -> None:
        self.width, self.height = width, height
        self.pixels = bytearray(WHITE) * (width * height)  # three bytes per pixel: red, green, blue
        self.undo: list[bytes] = []  # undo-history


canvases: dict[str, Canvas] = {}
trash: dict[str, Canvas] = {}  # delete-keeps-pixels


class Failure(Exception):
    def __init__(self, status: int, code: str) -> None:
        self.status, self.code = status, code


def send(event: dict) -> None:
    """One connection to the analytics service with one request; its reply is read and ignored."""
    if ANALYTICS is None:
        return
    host, port = ANALYTICS
    body = json.dumps(event).encode()
    head = (
        f"POST {ANALYTICS_PATH} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\n"
        f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n"
    )
    try:
        with socket.create_connection(ANALYTICS, timeout=1) as s:
            s.sendall(head.encode() + body)
            s.shutdown(socket.SHUT_WR)
            while s.recv(4096):
                pass
    except OSError:
        pass


def capture(event: dict) -> None:
    """Reports an event to the analytics service in the background, so the response does not wait for it."""
    if ANALYTICS is None:
        return
    if VARIANT == "batched-capture":
        with queue_lock:
            queued.append(event)
            if len(queued) == 1:
                timer = threading.Timer(FLUSH_AFTER, flush)
                timer.daemon = True
                timer.start()
        return
    threading.Thread(target=send, args=(event,), daemon=True).start()


def flush() -> None:
    """batched-capture: sends the queued batch."""
    with queue_lock:
        events = queued[:]
        queued.clear()
    for event in events:
        send(event)


def valid_name(raw: str, creating: bool = False) -> str:
    name = unquote(raw)
    pattern = NAME_BACKTRACKING if creating and VARIANT == "backtracking-name" else NAME
    if not 1 <= len(name) <= MAX_NAME or not pattern.fullmatch(name):
        raise Failure(400, "invalid_name")
    return name


def existing(name: str, reading: bool = False) -> Canvas:
    canvas = canvases.get(name)
    if canvas is None and reading and VARIANT == "slow-miss":
        # Retries the lookup, in case a PUT is about to create the canvas.
        for _ in range(MISS_RETRIES):
            time.sleep(MISS_WAIT)
            canvas = canvases.get(name)
    if canvas is None:
        raise Failure(404, "not_found")
    return canvas


def side(body: dict, field: str) -> int:
    n = body.get(field)
    if not isinstance(n, int) or isinstance(n, bool) or not 1 <= n <= MAX_SIDE:
        raise Failure(400, "invalid_size")
    return n


def put(raw: str, body: object) -> tuple[int, object]:
    name = valid_name(raw, creating=True)
    if not isinstance(body, dict):
        raise Failure(400, "invalid_size")
    width, height = side(body, "width"), side(body, "height")
    if sum(c.width * c.height for c in canvases.values()) + width * height > CAPACITY:
        raise Failure(507, "full")
    status = 200 if name in canvases else 201
    canvases.pop(name, None)  # frees the old canvas before the new one is allocated
    canvases[name] = Canvas(width, height)
    if status == 201:
        capture({"event": "canvas_created", "name": name})
    return status, {"width": width, "height": height}


def fill(raw: str, body: object) -> tuple[int, object]:
    canvas = existing(valid_name(raw))
    colour = body.get("colour") if isinstance(body, dict) else None
    if not isinstance(colour, str) or not COLOUR.fullmatch(colour):
        raise Failure(400, "invalid_colour")
    rgb = bytes.fromhex(colour[1:])
    if VARIANT == "undo-history":
        canvas.undo.append(bytes(canvas.pixels))
    if VARIANT == "slow-fill":
        for i in range(0, len(canvas.pixels), 3):
            canvas.pixels[i : i + 3] = rgb
    elif VARIANT == "fill-copies":
        # Builds the whole canvas's colours first, so for a moment it holds the canvas twice.
        canvas.pixels[:] = rgb * (canvas.width * canvas.height)
    else:
        row = rgb * canvas.width
        for y in range(canvas.height):
            canvas.pixels[len(row) * y : len(row) * (y + 1)] = row
    return 204, None


def pixel(raw: str, x: int, y: int) -> tuple[int, object]:
    canvas = existing(valid_name(raw), reading=True)
    if x >= canvas.width or y >= canvas.height:
        raise Failure(404, "not_found")
    i = 3 * (y * canvas.width + x)
    return 200, {"colour": "#" + canvas.pixels[i : i + 3].hex()}


def delete(raw: str) -> tuple[int, object]:
    name = valid_name(raw)
    existing(name)
    canvas = canvases.pop(name)
    if VARIANT == "delete-keeps-pixels":
        trash[name] = canvas
    return 204, None


def route(method: str, path: str, raw_body: bytes) -> tuple[int, object]:
    try:
        body = json.loads(raw_body) if raw_body else None
    except ValueError:
        body = None
    if method == "GET" and (m := PIXEL.fullmatch(path)):
        return pixel(m[1], int(m[2]), int(m[3]))
    if method == "POST" and (m := FILL.fullmatch(path)):
        return fill(m[1], body)
    if m := CANVAS.fullmatch(path):
        if method == "PUT":
            return put(m[1], body)
        if method == "DELETE":
            return delete(m[1])
    raise Failure(404, "not_found")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_PUT(self) -> None:
        self.dispatch("PUT")

    def do_GET(self) -> None:
        self.dispatch("GET")

    def do_POST(self) -> None:
        self.dispatch("POST")

    def do_DELETE(self) -> None:
        self.dispatch("DELETE")

    def dispatch(self, method: str) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        try:
            status, body = route(method, self.path, raw)
        except Failure as f:
            status, body = f.status, {"error": f.code}
        except Exception:
            status, body = 500, {"error": "internal"}
        data = json.dumps(body).encode() if body is not None else b""
        self.send_response(status)
        if data:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, format: str, *args: object) -> None:
        pass


def analytics(url: str) -> tuple[str, int, str]:
    """`http://<host>[:<port>]<path>` as its host, port and path."""
    parts = urlsplit(url)
    if parts.scheme != "http" or not parts.hostname:
        raise argparse.ArgumentTypeError(f"not an http URL: {url}")
    return parts.hostname, parts.port or 80, parts.path or "/"


def main() -> None:
    global VARIANT, ANALYTICS, ANALYTICS_PATH
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=0, help="0 picks a free port")
    parser.add_argument("--variant", choices=VARIANTS, default="correct")
    parser.add_argument("--analytics", type=analytics, help="http://<host>:<port>/<path> to report events to")
    args = parser.parse_args()
    VARIANT = args.variant
    if args.analytics:
        host, port, ANALYTICS_PATH = args.analytics
        ANALYTICS = (host, port)

    server = HTTPServer(("127.0.0.1", args.port), Handler)
    print(f"listening on {server.server_address[1]}", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    sys.exit(main())
