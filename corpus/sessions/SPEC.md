# sessions

Session tokens that expire, over HTTP with JSON bodies. It exercises what kv-store and accounts do not:
behaviour that depends on the time. Every planted bug shows only after time has passed, so the framework
can catch it only by controlling the service's clock and moving it between requests.

## Interface

Request and response bodies are JSON (`application/json`). A token is a string chosen by the service. A
time is a whole number of seconds since the Unix epoch. A lifetime (`ttl`) is a whole number of seconds,
from 1 to 86400. A failed request answers with `{"error": <code>}`, where the code is one of those below.

| Request | Response |
|---|---|
| `POST /sessions` with `{"ttl": <n>}` | `201 {"token": <token>, "expires_at": <now + n>}`. The token has never been returned before. |
| `GET /sessions/<token>` | `200 {"expires_at": <expiry>}` |
| `POST /sessions/<token>/refresh` | `200 {"expires_at": <now + ttl>}`, where `ttl` is the session's own lifetime |
| `DELETE /sessions/<token>` | `204` with an empty body |

Errors are checked in this order, and the first that applies is the answer:

1. `400 invalid_request`: the body of `POST /sessions` is not a JSON object with a `ttl` field, or `ttl` is
   not a number (a string or boolean is not).
2. `400 invalid_ttl`: `ttl` is less than 1 or greater than 86400.
3. `404 not_found`: the token was never returned, or its session was deleted. Any other path is also
   `404 not_found`.
4. `401 expired`: for `GET` and refresh, the session has expired.

## Time

The service reads the current time (`now`) from the system's wall clock, in whole seconds, rounding
down.

- A session **expires at** its `expires_at`. It is valid while `now < expires_at`, and expired from that
  second on: at `now = expires_at` it is already expired.
- A session's lifetime is **fixed**: reading it with `GET` does not change its expiry. Only refresh does.
- **Refresh** sets the expiry to `now` plus the session's lifetime, counted from the time of the refresh,
  not from when the session was created. An expired session cannot be refreshed. It stays expired.
- **Delete** works on any session the service knows, expired or not. Afterwards its token is unknown.

## State

The service starts with no sessions and loses them when the process exits. Expired sessions are kept
until they are deleted. After any sequence of requests and any movement of the clock:

- a token is never returned twice;
- a session's `expires_at` is the time of its creation or of its last refresh, plus its lifetime;
- no request returns a `5xx` status.

## Running

```sh
devbox run -- python3 corpus/sessions/server.py --port 0 --variant correct   # from the repository root
```

The server prints `listening on <port>` as its first line. `--variant` selects a planted bug. The variants
and their expected failures are listed in [`expected.json`](expected.json).

In `expected.json`:

- `{"op": "timestep", "seconds": <n>}` is a step that sends no request. The clock moves `n` seconds forward
  before the next step. Apart from these steps, the clock does not move during a case.
- A step names a session by the `create` step that made it: `"session": 1` is the session the first
  `create` returned, whatever its token. `"token"` gives a literal token instead, such as one that was
  never returned.
- A `create` step's expected token is `"new"`: a token not returned before.
- Times (`expires_at`) count **seconds after the case started**, because the time a case starts at is the
  framework's choice. `"expires_at": 2` is two seconds after the start.
