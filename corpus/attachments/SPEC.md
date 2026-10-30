# attachments

Named blobs stored on disk, with a webhook told about every change. It exercises what the other entries do
not: effects outside the responses. Every planted bug answers every request correctly. It shows only in
the files the service writes, the connections it makes, or how soon it writes a file, so the framework can
catch it only by observing those effects and checking them against the specification.

## Interface

A **key** is 1 to 64 printable ASCII characters (`0x20` to `0x7E`), including `.` and `/`. In a path it is
URL-encoded, so a `/` in a key is sent as `%2F`. A **value** is any sequence of bytes, possibly empty.

| Request | Response |
|---|---|
| `PUT /attachments/<key>` with the value as the body | `201` if the key was not stored, `200` if it was |
| `GET /attachments/<key>` | `200` with the value as the body |
| `DELETE /attachments/<key>` | `204` |

Every response other than `GET`'s `200` has an empty body. Errors are checked in this order:

1. `400`: the key is empty, longer than 64 characters, or has a character outside printable ASCII.
2. `404`: for `GET` and `DELETE`, the key is not stored. Any other method or path is also `404`.

## Files

The service keeps each stored value in a file of its own, directly in its **data directory**, `/data`.
The file holds exactly the value, byte for byte. Its name is the service's choice, but stays the same
while the key is stored. The service creates the data directory when it starts, if
it does not exist; what it does before it is ready is not an effect of any request.

- The service creates, changes and deletes files **only directly in the data directory**: nowhere else
  in the filesystem, and not in a directory below it.
- A `PUT` that stores a new key creates one file. A `PUT` that replaces a value with a different one
  changes that key's file. A `PUT` with the value the key already has changes no files.
- A `DELETE` deletes that key's file and creates none.
- A `GET`, and any request that fails, changes no files.
- After any sequence of requests, the data directory holds exactly one file for each stored key.

A file written through a temporary file that is then renamed counts as one created or changed file, as
long as the temporary file is gone when the response is sent.

The service may finish a change to a file **after it answers**, as a write-behind cache does, but within
**100 ms** of the request that caused it, counted from the moment the request starts to be sent to the
moment the file is in its final state. Until then, every request still sees the new value. The correct
version makes every change before it answers.

## Notifications

The service is told a **webhook** URL (`--webhook http://<host>:<port><path>`), whose host is a name or an
address. It sends a notification for every change, and makes no other outbound connection.

- A notification is one TCP connection to the webhook, carrying one HTTP request:
  `POST <path>` with the JSON body `{"event": <event>, "key": <key>}`, where the event is `"created"`,
  `"replaced"` or `"deleted"`. The service closes its side after the request, reads the reply until the
  webhook closes, and ignores what it says.
- A change is a `PUT` that stores a new key (`created`), a `PUT` that replaces a value with a different
  one (`replaced`), or a successful `DELETE` (`deleted`). Each change sends exactly one notification. A
  `PUT` with the value the key already has is not a change.
- A notification is sent **before the response** to the request that caused it, so every notification
  belongs to one request.
- If the webhook cannot be reached or fails, the request still succeeds. Without `--webhook`, no
  notifications are sent.

## State

The service starts with no stored keys. Its state is the files in its data directory, and the changes it
has not finished yet (see [Files](#files)). After any sequence of requests:

- `GET` returns the value of the last successful `PUT` of its key, unless a `DELETE` of the key came after
  it;
- no request returns a `5xx` status.

## Running

```sh
devbox run -- python3 corpus/attachments/server.py --port 0 --variant correct \
  --data "$TMPDIR/attachments"                    # from the repository root
```

The server prints `listening on <port>` as its first line. `--variant` selects a planted bug, and
`--data` replaces `/data` for running on a host. The variants and their expected failures are listed in
[`expected.json`](expected.json).

In `expected.json`, each step's outcome is its response and its effects:

- `status` and `body`: the response, with the body as text.
- `files`: the files the request created, changed or deleted, each a `path`, a `change` (`created`,
  `modified` or `deleted`) and, unless it was deleted, its `contents` as text, sorted. Where a change came
  too late, it also has `elapsed_ms`, the time from the start of the request: the bound (`{"at_most": <n>}`)
  in `expected`, and a time the bug is known to exceed (`{"at_least": <n>}`) in `observed`, since a
  measured time differs from one run to the next. A path in the data directory is written with `*` for the name the
  service chose: `/data/*` is a file directly in the data directory, `/data/a/*` a file in a directory
  `a` below it.
- `connections`: the outbound connections the request made, in order, each with the destination it went
  `to`. `"webhook"` is the webhook, and a connection to it also gives the request's `method`, `path` and
  JSON `body`. Any other destination is written as `<host>:<port>`, with the name the service looked up.
