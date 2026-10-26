# kv-store

An in-memory key-value store over HTTP. It exercises stateful testing: a model, commands and an invariant.

## Interface

Keys match `[A-Za-z0-9_-]{1,64}`. Values are any UTF-8 text, including the empty string. All response bodies
are `text/plain; charset=utf-8`.

| Request | Response |
|---|---|
| `PUT /kv/<key>` with the value as body | `201` if the key was new, `200` if it replaced a value. Empty body. |
| `GET /kv/<key>` | `200` with the stored value, or `404` if the key is absent. |
| `DELETE /kv/<key>` | `204` if the key was removed, or `404` if it was absent. Empty body. |
| `GET /size` | `200` with the number of stored keys as decimal text. |
| any `/kv/<key>` request with an invalid key, or any request whose body is not UTF-8 | `400`. |
| `PUT` or `DELETE` on `/size` | `405`. |
| any other path | `404`. |

## State

The store starts empty and is lost when the process exits. After any sequence of requests:

- `GET /kv/<key>` returns the value of the latest `PUT` to that key, unless a `DELETE` of that key came after
  it;
- **invariant:** `GET /size` equals the number of keys that `GET` would return `200` for;
- no request returns a `5xx` status.

## Running

```sh
devbox run -- python3 corpus/kv-store/server.py --port 0 --variant correct   # from the repository root
```

The server prints `listening on <port>` as its first line. `--variant` selects a planted bug. The variants
and their expected failures are listed in [`expected.json`](expected.json).
