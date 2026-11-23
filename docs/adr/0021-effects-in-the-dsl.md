# 0021. Effects in the DSL

- **Status:** Accepted; effect lines go `to` a destination, take `with` and `within` after their head, and match one effect each, by [0040](0040-make-the-dsl-s-syntax-consistent.md); may name a dependency's port and take `answered with`, by [0031](0031-imitated-dependencies-in-the-dsl.md)
- **Date:** 2026-10-29
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0012](0012-syntax-of-the-dsl-version-1.md), [0013](0013-run-configuration.md), [0014](0014-command-line-interface.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [0017](0017-test-services-that-depend-on-other-services.md),
  [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

ADR 0011 lists "expected and forbidden file and network effects" among what the language must express. The
virtualization layer can already observe both kinds of effect (ADR 0007, criteria 2 and 4): the guest agent
lists the files changed under the service's root, and the host-side network records every outbound
connection the guest attempts. A specification cannot use either yet.

The corpus entry [`attachments`](../../corpus/attachments/SPEC.md) needs both. It stores each value in a
file of its own in `/data`, holding exactly the value, and notifies a webhook of every change before it
answers. Its nine planted bugs all answer every request correctly, so a specification that checks only
responses passes them all:

- `stray-log`: every `PUT` also appends to `/tmp/attachments.log`;
- `unescaped-key`: a key with a `/` writes into a directory below `/data`, or above it;
- `read-writes`: `GET` writes the value back to its file;
- `delete-keeps-file`: `DELETE` renames the file instead of deleting it;
- `phone-home`: the first `PUT` also connects to `telemetry.example:443`;
- `missing-notify`: `DELETE` sends no notification;
- `notify-unchanged`: a `PUT` of the value the key already has sends a notification;
- `newline-on-disk`: every file holds its value with a newline added, which reading removes again;
- `wrong-event`: a `PUT` that stores a new key notifies the event `"replaced"` instead of `"created"`.

This record decides the syntax and meaning of effects, with `attachments` written out in full as the
worked example (ADR 0011). It goes beyond the least that `attachments` needs where a real service would
otherwise be out of reach at once: services choose the names of their files, write below directories, and
the contents of a file are as much a service's behaviour as a response body.

Two earlier records bear on the form:

- ADR 0012 says that interactions which are not a reply to an action, such as webhooks, "are not fitted
  into `expect`", because `expect` lists the fields of the response. This record keeps that reason, since
  an effect does not become a field of the response, but replaces the conclusion (option 1).
- ADR 0019's consequences expected that effects would be invariants. That was an expectation, not a
  decision; option 1 revisits it.

Four facts about the observations shape the meaning. The agent reports changes since the guest booted, as
paths with a kind of change. A file that is created and then removed before the agent is asked does not
appear. The network records the destination address of each connection, but not what is sent on it. And
the guest has no name resolution: a service that looks up a host name finds nothing.

## Options considered

1. **Where effects are stated.**
   - (a) **As invariants over the environment**, checked after every action, as ADR 0019 expected. They
     suit rules about the state of the disk, but most of `attachments`' rules are about what one request
     did, depending on which rule matched: an unchanged `PUT` notifies nobody, a changed one notifies once.
     An invariant would have to name the action and its rule, which the action already knows.
   - (b) **New kinds of line in an action**, next to `expect`: `creates a file in "/data"`,
     `connects to "hooks.test:80"`. Reads as prose, but adds a construct per kind of effect, each with its own
     verb, for what is in every case an expectation.
   - (c) **More `expect` lines.** A rule's `expect` lines state the outcome of the request: one for the
     response, as now, and one for each effect: `expect file created at "/data/{any name}"`,
     `expect connection on "hooks.test:80"`. Effects reuse the form of a response expectation, a subject
     followed by fields after commas, and the patterns, bindings and `where` of a response. A reader learns
     one construct, and the rule's `expect` lines become the whole outcome. Each effect stays a line of its
     own, not a field of the response, which is what ADR 0012 cared about.
2. **What an action that states no effect is allowed to do.**
   - (a) **Open world**: only the effects stated are checked. `stray-log`, `phone-home` and `read-writes`
     are caught only if the author thought to forbid each.
   - (b) **Closed world**: a rule's `expect` lines are **everything** the request did. An effect that no
     line accounts for is a violation, and so is a line that nothing matched. This is how a JSON object
     already matches, exactly unless it ends with `...` (ADR 0015), and it is what lets a reviewer read
     the expectations as a complete list. Existing specifications gain "writes no files and connects
     nowhere" for every action, which kv-store, accounts and sessions meet.
   - (c) Closed world with allowances declared once for the service, such as "may write anywhere below
     `/var/log`". No corpus entry needs one yet, and an allowance is easy to add to (b) later; it is
     harder to take one away.
3. **How a file's path is matched.** The service often chooses names, and may write below a directory.
   - (a) A file directly in a directory, with any name, or an exact path. Too little: a name cannot be
     remembered, so a later request cannot say *which* file it changes or deletes, and nothing below a
     directory can be allowed.
   - (b) Glob patterns (`"/data/*.blob"`, `"/data/**"`). Familiar, but a second pattern language beside the
     language's own patterns, without bindings.
   - (c) Regular expressions, as in `text matching`. Precise, but a path full of escaped slashes is hard to
     read, and captures would be a second binding mechanism beside `any`.
   - (d) **The patterns the language already has, in a path.** A path is a string, so `{expression}`
     inserts a value, as in a request's path: `"/data/{files[key]}"`. `{any name}` matches part of the
     path and binds it, as `any` does in a JSON body; in a path it stops at `/`, so it matches within one
     segment, as in `"/data/{any name}.blob"`. `...` at the end of a path matches anything below it, at any
     depth, as `...` in a JSON object allows any further fields: `"/var/log/..."`. `where` adds conditions
     on what was bound. A name bound when a file is created goes into the model with `afterwards`, so the
     request that later changes or deletes the file names it exactly.
4. **File contents.**
   - (a) Not checked. `newline-on-disk` passes, and a service that stores the wrong thing on disk while
     answering from a cache is invisible.
   - (b) **A field of a file expectation, matched like a response body**: `contents value`, or a JSON
     pattern with `...` and `any`, or text with `{…}` and `{any name}`. Left out, it is not checked, as a
     response field is not. The agent reads the contents of created and changed files from the overlay.
5. **How the service's outbound connections are named.** A service learns where to connect in many ways:
   a host name built into its code (`api.stripe.com`), a configuration file in its image, an environment
   variable it reads, or an argument. The framework must not depend on which, or a service would have to
   change to be tested (ADR 0003). In every option below, the framework intercepts connections however the
   service learned the destination: it owns the VM's network, so it can capture a connection to any
   address, and for names it answers the service's lookups itself, with addresses it controls, and
   remembers which name each address stands for.
   - (a) An address the framework chooses, passed to the service through `command` or `env` as
     `"{webhook}"`, as ports are (ADR 0013). Works only for a service that takes its destinations as
     configuration, and only for configuration the `service` block can reach.
   - (b) A named endpoint in the `service` block, declared by the destination the service uses
     (`endpoint webhook = "hooks.test:80"`), and expected by its name. One name for one dependency, but the
     name is not part of how the service is set up: it is a value the specification names for its own
     reading, and belongs with naming values in general, which is a question of its own.
   - (c) **The destination written in each `expect` line**: `expect connection on "hooks.test:80"`, a host
     name or an address, with a port. Nothing is declared. A destination used by several actions is
     repeated, until the language can name a value once.
   - (d) The full design of ADR 0017's dependencies. That record is still `Proposed`, and leaves its syntax
     to a later record.
6. **What the service sent on a connection, and what the framework answers.** A webhook is checked only
   halfway if the specification can say that a notification was sent but not what it said, and
   `wrong-event` passes.
   - (a) Nothing: a connection is matched by its destination only.
   - (b) The bytes the service sent, matched as text like a file's `contents`. Enough for a plain TCP
     protocol, but for HTTP the bytes include headers, their order and the framing, which a specification
     should not have to match. And most HTTP clients do not close their side after sending: they wait for a
     response, so a framework that only reads never sees the end.
   - (c) **HTTP requests understood as requests, written as a request line is.**
     `expect http POST "/events" on "hooks.test:80" with body {"event": "created", "key": key}` is the
     line that sends a request to the service, `request http PUT "/attachments/{key}" on api with body
     value`, with `expect` in place of `request`: the protocol, the method, the path, `on` where the
     request goes, and `with body`. A reader sees one form for requests the service receives and requests
     it sends. `on` is kept for a host and port, though `to` may read better for one, so that both lines
     use the same word; whether both change to `to` is part of the open question on addressing services.
     The one difference is what leaving the body out means: a request line without
     `with body` sends no body, an expectation without it does not check the body. The framework reads one
     HTTP/1.1 request from the connection, answers `204 No Content`, and closes. A fixed answer is enough for a
     service that only notifies or ignores the answer; one that needs a real answer (an id from a payment
     service) needs ADR 0017's imitation, which will replace the fixed answer with one the specification
     gives. For other protocols, `expect connection on` takes `contents`, as in (b), and the framework
     reads until the service closes its side.
   - (d) As (c), but with the destination and path in one string after `to`, and the body as a field after
     a comma: `expect http POST to "hooks.test:80/events", body …`. Shorter, but close enough to the request
     line to read as the same thing and different enough in its words to be learned twice.
   - (e) As (c), but with the method and path as fields of their own: `expect http request to
     "hooks.test:80", method "POST", path "/events", body …`. Each field could be left out, but it is a
     second form for an HTTP request beside the request line, and a longer one.
7. **Without isolation** (`pbt run --no-isolation`, ADR 0014), nothing can observe effects.
   - (a) **A specification that expects any effect is refused**, with exit code 2, as ADR 0020 refuses
     one that uses `now`. One that expects none runs as before, and the report says that effects were not
     checked, as ADR 0013 already requires.
   - (b) Run it and skip the effect lines. `attachments` would pass every bug, and a run that says "no
     violation" when it means "could not look" is worse than one that refuses.
8. **When effects are observed.** After the response, the framework compares the agent's list of file
   changes and the network's connections with the lists taken before the request. A **baseline** is taken
   once the service is ready, before the VM is saved, so what the service does while starting is not an
   effect of the first request. Work the service does after it answers may land in the next action's
   window; specifying it is part of ADR 0020's open question on behaviour without a request.

## Decision

1c, 2b, 3d, 4b, 5c, 6c, 7a, 8, if accepted.

### `attachments` in the proposed syntax

```text
// Named blobs on disk, with a webhook told about every change.
service attachments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--webhook", "http://hooks.test/events"]
  port api = 8080
  ready_timeout = 10s
}

// The value of every stored key, and the name of the file in /data that holds it.
state store = empty map
state files = empty map

random keys = earlier keys or text matching /[ -~]{1,64}/
// Keys the service must refuse.
random long_keys = text matching /[A-Za-z0-9]{65,80}/
random values = earlier values or text

// Each value is a file of its own, directly in /data, holding exactly the value. Every change is
// notified.
action put(key from keys, value from values) {
  request http PUT "/attachments/{key}" on api with body value
  when key not in store   -> {
    expect status 201, body ""
    expect file created at "/data/{any name}", contents value
    expect http POST "/events" on "hooks.test:80" with body {"event": "created", "key": key}
    afterwards files[key] becomes name
  }
  when store[key] = value -> expect status 200, body ""
  otherwise               -> {
    expect status 200, body ""
    expect file changed at "/data/{files[key]}", contents value
    expect http POST "/events" on "hooks.test:80" with body {"event": "replaced", "key": key}
  }
  afterwards store[key] becomes value
}

action put_long(key from long_keys) {
  request http PUT "/attachments/{key}" on api with body ""
  expect status 400, body ""
}

// Reading changes nothing.
action get(key from keys) {
  request http GET "/attachments/{key}" on api
  when key in store -> expect status 200, body store[key]
  otherwise         -> expect status 404, body ""
}

action delete(key from keys) {
  request http DELETE "/attachments/{key}" on api
  when key in store -> {
    expect status 204, body ""
    expect file deleted at "/data/{files[key]}"
    expect http POST "/events" on "hooks.test:80" with body {"event": "deleted", "key": key}
  }
  otherwise         -> expect status 404, body ""
  afterwards key not in store
  afterwards key not in files
}
```

How each bug is caught, at the last step of its minimal case:

| Bug | Effect no line accounts for | Line nothing matched |
|---|---|---|
| `stray-log` | `/tmp/attachments.log` created | |
| `unescaped-key` | `/data/a/a%2F.blob` created | `file created at "/data/{any name}"`: `{any}` stops at `/` |
| `read-writes` | `/data/a.blob` changed | |
| `delete-keeps-file` | `/data/a.blob.deleted` created | |
| `phone-home` | connection to `telemetry.example:443` | |
| `missing-notify` | | `http POST "/events" on "hooks.test:80"`, event `"deleted"` |
| `notify-unchanged` | request to `hooks.test:80`, event `"replaced"` | |
| `newline-on-disk` | `/data/a.blob` created, contents `"\n"` | the same file, contents `""` |
| `wrong-event` | request to `hooks.test:80`, event `"replaced"` | the same request, event `"created"` |

`get`, `put_long` and the `404` rules expect no effects, so the closed world says they have none. No line
forbids `/tmp` or `telemetry.example`: nothing allows them.

### New elements

- **Effect expectations** are `expect` lines. A rule, or an action without rules, has exactly one `expect`
  line for the response, as now, and any number for effects, in a block:

  | Line | Matches one |
  |---|---|
  | `expect file created at <path>[, contents <value>]` | file that did not exist before the request and does after |
  | `expect file changed at <path>[, contents <value>]` | file that existed before and after, whose contents or metadata changed |
  | `expect file deleted at <path>` | file that existed before the request and does not after |
  | `expect http <METHOD> "<path>" on "<host>:<port>" [with body <value>]` | HTTP request with that method and path, sent to that destination |
  | `expect connection on "<host>:<port>"[, contents <value>]` | TCP connection to that destination, for a protocol other than HTTP |

  Each line matches exactly one effect, so two connections are two lines. An effect line outside the rules
  applies whatever rule matched, as `afterwards` does. Directories are not effects: creating `/data/a/`
  and a file in it is one effect, the file.
- **Paths** are absolute strings in the service's filesystem. In a path:
  - `{<expression>}` inserts a text value as it is (not URL-encoded, unlike a request's path). A value
    that contains `/` is a mistake in the specification.
  - `{any <name>}` matches one or more characters other than `/`, and binds them as text, usable in `where`
    and in the rule's `afterwards` lines, as a binding in a response is (ADR 0015). Two `{any}` side by
    side are an error.
  - `...` as the last segment (`"/var/log/..."`) matches any path below, at any depth.
- **Contents** is matched like a response body: text, with `{…}` and `{any <name>}` (here matching any
  characters), or a JSON pattern. Contents that are not UTF-8 text match no pattern. `{any <name>}` in a
  text pattern becomes available in response bodies too, with the same meaning.
- **`where`** after a file expectation adds conditions on its bindings, as after a response expectation.
- **The closed world.** A rule's `expect` lines, with the effect lines outside the rules, are all the
  request may do. After the response, the framework pairs each observed effect with one line that matches
  it in every field it gives. Anything left over on either side is an `effect` violation, reported with the
  effects no line accounts for and the lines nothing matched. A line and an effect that agree on the kind
  and the path or destination but not on the other fields are reported together, as a difference in
  those fields. An action without a
  request (ADR 0020) has no effects, and none are observed for it.
- **What counts as an effect** is the net change of the request: a temporary file created and removed, or
  renamed over another, while the request was handled is not seen. A file created and then changed in the
  same request is created. A file changed by an earlier request is changed again when its contents or
  metadata change.
- **Destinations.** The destination after `on`, in `expect http` and in `expect connection`, is a string:
  the host name or IPv4 address the service connects to, and the port. It is written literally, so the
  framework knows from the specification alone which destinations to accept. A destination is either HTTP
  or not, across the whole specification: naming it in both kinds of line is an error. A connection to a
  destination that no line in the specification names is refused, and is still an effect.
- **HTTP requests.** On a connection to an HTTP destination, the framework reads one HTTP/1.1 request,
  with a body framed by `Content-Length` or chunked, answers `204 No Content`, and closes the connection.
  Each request is one effect. The method is written as in a request line. The path is matched like a
  file's path: `{…}` inserts a value, URL-encoded as in a request line, and `{any <name>}` matches and
  binds part of one segment; the query, if any, is part of the path, as sent. The body after `with body`
  is matched like a response body: text with `{…}` and `{any <name>}`, or a JSON pattern, which matches a
  body that parses as JSON. Without `with body`, the body is not checked. Headers are not checked, as a
  response's headers are not yet. Bindings in the path and the body are usable in `where` and
  `afterwards`, as in a response.
- **Other connections.** On a connection to any other expected destination, the framework reads until the
  service closes its side, and closes without answering. `contents` is matched against what was read, as
  text, like a file's contents.
- **Name resolution.** The framework answers every DNS lookup the service makes, for any name, with an
  address on the VM's network that stands for that name. A connection to it is reported by the name the
  service looked up and the port, such as `telemetry.example:443`. A lookup is not an effect; the
  connection that follows is.
- **The baseline** is taken once the service is ready, before the VM is saved.
- **Without isolation.** With `--no-isolation`, a specification with an effect expectation is refused with
  exit code 2: "`attachments.pbt` expects effects, which need a VM to observe; run it without
  `--no-isolation`". One without them runs, and the report says that effects were not checked. `pbt check`
  and `pbt fmt` work as before.
- **ADR 0012's sentence** that interactions which are not a reply "are not fitted into `expect`" is replaced:
  they are expected with `expect` lines of their own, not as fields of the response.

### Out of scope

- An answer other than `204 No Content`, which ADR 0017's imitation will give; request headers; several
  requests on one connection; HTTP versions other than 1.1; faults; UDP other than name resolution.
- TLS. A connection to port 443 can be matched by its destination, as `expect connection on`; reading the
  request inside it needs the service to trust a certificate the framework issues, which is its own
  record.
- A destination with any port, or a pattern over destinations.
- Naming a value once, such as a destination several actions expect (option 5b).
- Invariants over the environment, such as the number of files in a directory.
- Allowances declared once for a service (logs, caches).
- Contents that are not text. Matching part of a text (a line in a log) or a value's shape (a file name,
  a token) with a regular expression, which is an open question of its own.
- Effects of work the service does after it answers, without a request.

## Consequences

- `attachments` can be specified and all nine bugs caught, but only in a VM, as with `sessions`. Its
  acceptance test runs with `devbox run test-vm`.
- `expect` means "the outcome of the request", of which the response is one part. A reviewer reads a rule's
  `expect` lines as everything the request did.
- Every specification run in a VM also checks that each request writes no files and connects nowhere.
  kv-store, accounts and sessions should meet that unchanged; if one does not, its effects are found, not
  hidden. With `--no-isolation`, they run as before.
- Adding a file the service writes as a matter of course, such as a log, means adding a line to every
  action that writes it, until allowances exist. `...` keeps that line short.
- `{any <name>}` in text patterns is new for response bodies as well, and the model can now hold names the
  service chose for files.
- `invariant` keeps ADR 0019's meaning; invariants over the environment are left for when a service needs
  them.
- A service is tested with the destinations it really uses, without being changed to accept them as
  configuration. Its host names, built in or configured, all resolve inside the VM, so nothing it does
  reaches the real network.
- `expect http` is where ADR 0017's dependencies attach: the fixed `204` gives way to an answer
  the specification states, or one an imitated dependency computes.
- A destination several actions expect is written in each of them, until the language can name a value
  once.
- ADR 0004's "side effect" violation kind is written `effect`, in reports and in `expected.json`.
- If accepted, ADR 0012's status line records that ADR 0021 replaces its sentence on interactions that are
  not a reply.

Work, once accepted:

1. Guest agent (`guest/agent`, `pbt-agent-proto`): report, for each changed file, enough to tell a second
   change to a file created earlier in the test case (size, modification time, inode), and the contents of
   created and changed files, up to a limit the report states.
2. `pbt-vm` and `pbt-net`: a baseline once the service is ready; a DNS resolver on the VM's network that
   gives each name an address of its own; for expected destinations, an HTTP/1.1 request reader that
   answers `204`, or a sink that reads until the service closes its side; per-request lists of file
   changes, connections and requests, by name where the service looked one up, from the runner.
3. `pbt-dsl`: effect `expect` lines; path patterns with `{…}`, `{any}` and `...`; `{any}` in text
   patterns; contents and request matching; the closed-world pairing and the `effect` violation. In the
   lexer, parser, checker, formatter and interpreter.
4. `crates/pbt`: refuse effects with `--no-isolation`; report unaccounted effects, unmatched lines and
   differences in contents and requests.
5. `corpus/attachments/attachments.pbt`, `crates/pbt-corpus/tests/attachments_vm.rs`, and the acceptance
   comparison of a failure's effects with `expected.json`.
6. `docs/language.md`.

New open questions if accepted: answers other than `204`, and request headers; TLS; naming a value once;
invariants over the environment; allowances; contents that are not text, and partial matches of text. The
open question on effect expectations is settled and removed.
