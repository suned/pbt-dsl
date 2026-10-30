# canvases

Named canvases of pixels, over HTTP with JSON bodies. It exercises what the other entries do not: the
resources a service uses. A request is a few bytes, but a canvas holds three bytes for every pixel, so a
single request can make the service hold megabytes or work through millions of pixels. The service also
reports to an analytics service in the background, without waiting for it before it answers. Every planted bug answers every
request correctly. It shows only in the time a request takes, in the memory the service holds, or in how
soon an event reaches the analytics service, so the framework can catch it only by measuring these and
checking them against the specification.

## Interface

Request and response bodies are JSON (`application/json`). A **name** is 1 to 64 characters: words of
lowercase letters and digits, separated by single dashes (`a`, `sky-2`, but not `-a`, `a-` or `a--b`). A
**side** (width or height) is an integer from 1 to 2048. A **colour** is `#` and six lowercase hexadecimal
digits, such as `#ff8000`. A failed request answers with `{"error": <code>}`, where the code is one of those
below.

| Request | Response |
|---|---|
| `PUT /canvases/<name>` with `{"width": <w>, "height": <h>}` | `201 {"width": <w>, "height": <h>}` if the name was not in use, `200` with the same body if it was. The canvas is new and white (`#ffffff`), and replaces any canvas of that name. |
| `POST /canvases/<name>/fill` with `{"colour": <colour>}` | `204` with an empty body. Every pixel of the canvas has that colour. |
| `GET /canvases/<name>/pixels/<x>/<y>` | `200 {"colour": <colour>}`, the colour of that pixel. `x` counts from 0 at the left, `y` from 0 at the top. |
| `DELETE /canvases/<name>` | `204` with an empty body |

Errors are checked in this order, and the first that applies is the answer:

1. `400 invalid_name`: the name breaks the rule above.
2. `404 not_found`: for fill, `GET` and `DELETE`, no canvas has that name; for `GET`, `x` is not less than
   the width or `y` not less than the height. Any other method or path is also `404 not_found`.
3. `400 invalid_size`: for `PUT`, the body is not a JSON object with integer `width` and `height` from 1 to
   2048 (a string or boolean is not an integer).
4. `400 invalid_colour`: for fill, the body is not a JSON object with a `colour` that is a colour.

## Analytics

The service is told an **analytics** URL (`--analytics http://<host>:<port><path>`), whose host is a name
or an address. When a `PUT` creates a canvas (a `201`), the service reports it, and it makes no other
outbound connection.

- An event is one TCP connection to the analytics service, carrying one HTTP request: `POST <path>` with the
  JSON body `{"event": "canvas_created", "name": <name>}`. The service closes its side after the request,
  reads the reply until the analytics service closes, and ignores what it says.
- An event is sent **in the background**: the response does not wait for it, and it may arrive before or
  after the response. It reaches the analytics service within **50 ms** of the request that caused it,
  counted from the moment that request starts to be sent to the moment the event has been received in full.
- If the analytics service cannot be reached or fails, the request still succeeds. Without `--analytics`,
  no events are sent.

## Resources

- **Time.** The service answers a `PUT` or fill that succeeds, which touches every pixel of a canvas,
  within **100 ms**, and every other request, including a `PUT` or fill it refuses, within **50 ms**,
  whatever its canvases hold. Time is counted from the moment the request starts to be sent to the moment
  the response has been received in full.
- **Memory.** The service works within a limit on its memory, at every moment. While it handles a request,
  it needs at most **2 MiB** more memory than it did when it became ready, plus **3 bytes for every pixel**
  of every canvas it stores before the request or after it, whichever is more. Once the request is done
  (its response sent and its event, if any, received), it needs at most 2 MiB plus 3 bytes for every pixel
  of every canvas it stores then. It keeps nothing for a canvas that was deleted or replaced, nothing for
  the colours a canvas had before a fill, and never holds a canvas twice, even briefly.

The memory bound is stated in terms of the canvases, not as a fixed limit: the number of canvases has no
limit, so neither has the memory a correct service needs.

## State

The service starts with no canvases and loses them when the process exits. After any sequence of requests:

- every pixel of a canvas has the colour of the last fill of that canvas, or white if it was never filled
  since its last `PUT`;
- no request returns a `5xx` status.

## Running

```sh
devbox run -- python3 corpus/canvases/server.py --port 0 --variant correct   # from the repository root
```

The server prints `listening on <port>` as its first line. `--variant` selects a planted bug. The variants
and their expected failures are listed in [`expected.json`](expected.json).

In `expected.json`, each step's outcome is its response, the events it caused (`connections`, each with
the request's `method`, `path` and JSON `body`, sent `to` the `"analytics"` service), and a resource where a
bound was exceeded:

- `elapsed_ms` beside the response: the time the request took, in milliseconds;
- `elapsed_ms` in an event: the time from the start of the request to the event received in full;
- `memory`: how many bytes more than when it became ready the service needed: at some moment during the
  step, or at its end, whichever the bound it exceeded is for.

In `expected`, each is the bound SPEC.md sets for that step (`{"at_most": <n>}`). In `observed`, it is a
value the bug is known to exceed (`{"at_least": <n>}`), not an exact measurement: a measured time or amount
of memory differs from one machine and run to the next. For the same reason, the sizes and name lengths in a
minimal case are large enough to fail on any machine, not the smallest that fails on one.

`{"op": "put_invalid", "name": <name>}` is a `PUT` of a canvas of 1 by 1 pixels with a name the service must
refuse.
