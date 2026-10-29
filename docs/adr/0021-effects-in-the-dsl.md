# 0021. Effects in the DSL

- **Status:** Proposed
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
answers. Its eight planted bugs all answer every request correctly, so a specification that checks only
responses passes them all:

- `stray-log`: every `PUT` also appends to `/tmp/attachments.log`;
- `unescaped-key`: a key with a `/` writes into a directory below `/data`, or above it;
- `read-writes`: `GET` writes the value back to its file;
- `delete-keeps-file`: `DELETE` renames the file instead of deleting it;
- `phone-home`: the first `PUT` also connects to `telemetry.example:443`;
- `missing-notify`: `DELETE` sends no notification;
- `notify-unchanged`: a `PUT` of the value the key already has sends a notification;
- `newline-on-disk`: every file holds its value with a newline added, which reading removes again.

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
     `connects to webhook`. Reads as prose, but adds a construct per kind of effect, each with its own
     verb, for what is in every case an expectation.
   - (c) **More `expect` lines.** A rule's `expect` lines state the outcome of the request: one for the
     response, as now, and one for each effect: `expect file created at "/data/{any name}"`,
     `expect connection to webhook`. Effects reuse the form of a response expectation, a subject followed
     by fields after commas, and the patterns, bindings and `where` of a response. A reader learns one
     construct, and the rule's `expect` lines become the whole outcome. Each effect stays a line of its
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
   change to be tested (ADR 0003).
   - (a) An endpoint whose address the framework chooses, passed to the service through `command` or `env`
     as `"{webhook}"`, as ports are (ADR 0013). Works only for a service that takes its destinations as
     configuration, and only for configuration the `service` block can reach.
   - (b) **An endpoint declared by the destination the service uses**: `endpoint webhook =
     "hooks.test:80"`, a host name or an address, with a port. The framework intercepts connections to it
     however the service learned it. It owns the VM's network, so it can capture a connection to any
     address; for names, it answers the service's lookups itself, with addresses it controls, and remembers
     which name each address stands for. A service configured by argument is given the same destination as
     a literal in its `command`. Interpolating the endpoint into `command`, as in (a), is not kept: every
     case it serves, (b) serves too, and a second way to name a destination is one more thing to read.
   - (c) Literal addresses in each `expect` line, without a declaration. The reviewer reads numbers and
     names repeated across actions instead of one name for one dependency.
   - (d) The full design of ADR 0017's dependencies. That record is still `Proposed`, and leaves its syntax
     to a later record.
6. **What an endpoint answers, and what the service sent it.** For now an endpoint accepts every
   connection, reads until the service closes its side, and closes without answering. What the service sent
   on a connection is not matched yet: a useful match needs the endpoint to speak the protocol (parse an
   HTTP request, send a response), which is ADR 0017's imitation and the work on faults. The form is left
   open for it: a field of `expect connection`, as `contents` is of a file.
7. **Without isolation** (`pbt run --no-isolation`, ADR 0014), nothing can observe effects.
   - (a) **A specification that expects any effect, or declares an endpoint, is refused**, with exit
     code 2, as ADR 0020 refuses one that uses `now`. One that expects none runs as before, and the report
     says that effects were not checked, as ADR 0013 already requires.
   - (b) Run it and skip the effect lines. `attachments` would pass every bug, and a run that says "no
     violation" when it means "could not look" is worse than one that refuses.
8. **When effects are observed.** After the response, the framework compares the agent's list of file
   changes and the network's connections with the lists taken before the request. A **baseline** is taken
   once the service is ready, before the VM is saved, so what the service does while starting is not an
   effect of the first request. Work the service does after it answers may land in the next action's
   window; specifying it is part of ADR 0020's open question on behaviour without a request.

## Decision

1c, 2b, 3d, 4b, 5b, 6, 7a, 8, if accepted.

### `attachments` in the proposed syntax

```text
// Named blobs on disk, with a webhook told about every change.
service attachments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--webhook", "http://hooks.test/events"]
  port api = 8080
  endpoint webhook = "hooks.test:80"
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
    expect connection to webhook
    afterwards files[key] becomes name
  }
  when store[key] = value -> expect status 200, body ""
  otherwise               -> {
    expect status 200, body ""
    expect file changed at "/data/{files[key]}", contents value
    expect connection to webhook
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
    expect connection to webhook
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
| `missing-notify` | | `connection to webhook` |
| `notify-unchanged` | connection to `webhook` | |
| `newline-on-disk` | `/data/a.blob` created, contents `"\n"` | the same file, contents `""` |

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
  | `expect connection to <endpoint>` | TCP connection to a declared endpoint |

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
  it, path and contents. Anything left over on either side is an `effect` violation, reported with the
  effects no line accounts for and the lines nothing matched. A line and an effect that agree on the kind
  and the path but not the contents are reported together, as a contents difference. An action without a
  request (ADR 0020) has no effects, and none are observed for it.
- **What counts as an effect** is the net change of the request: a temporary file created and removed, or
  renamed over another, while the request was handled is not seen. A file created and then changed in the
  same request is created. A file changed by an earlier request is changed again when its contents or
  metadata change.
- **Endpoints.** `endpoint <name> = "<host>:<port>"` in the `service` block declares a destination the
  service connects to, by the host name or IPv4 address and the port it uses. The framework intercepts
  every TCP connection to it, accepts it, reads until the service closes its side, and closes. The name is
  only what the specification calls it; it does not appear in `command` or `env`. Endpoint and port names
  share one namespace.
- **Name resolution.** The framework answers every DNS lookup the service makes, for any name, with an
  address on the VM's network that stands for that name. A connection to it is reported by the name the
  service looked up and the port: to a declared endpoint, or, for any other name, as `telemetry.example:443`,
  and then refused. A lookup is not an effect; the connection that follows is.
- **The baseline** is taken once the service is ready, before the VM is saved.
- **Without isolation.** With `--no-isolation`, a specification with an effect expectation or an
  `endpoint` is refused with exit code 2: "`attachments.pbt` expects effects, which need a VM to observe;
  run it without `--no-isolation`". One without them runs, and the report says that effects were not
  checked. `pbt check` and `pbt fmt` work as before.
- **ADR 0012's sentence** that interactions which are not a reply "are not fitted into `expect`" is replaced:
  they are expected with `expect` lines of their own, not as fields of the response.

### Out of scope

- What the service sends on a connection, and what an endpoint answers (option 6); faults; UDP other than
  name resolution. A connection to port 443 is matched by its destination; matching what is sent on it
  would also need the service to trust a certificate the framework issues.
- An endpoint for a host on any port, or a name that only part of the service's lookups use.
- Invariants over the environment, such as the number of files in a directory.
- Allowances declared once for a service (logs, caches).
- Contents that are not text, and a pattern for part of a text (a line in a log).
- Effects of work the service does after it answers, without a request.

## Consequences

- `attachments` can be specified and all eight bugs caught, but only in a VM, as with `sessions`. Its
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
- `endpoint` is the first part of ADR 0017's dependencies. What an endpoint answers, and what it was sent,
  extend this declaration rather than replace it.
- ADR 0004's "side effect" violation kind is written `effect`, in reports and in `expected.json`.
- If accepted, ADR 0012's status line records that ADR 0021 replaces its sentence on interactions that are
  not a reply.

Work, once accepted:

1. Guest agent (`guest/agent`, `pbt-agent-proto`): report, for each changed file, enough to tell a second
   change to a file created earlier in the test case (size, modification time, inode), and the contents of
   created and changed files, up to a limit the report states.
2. `pbt-vm` and `pbt-net`: a baseline once the service is ready; a DNS resolver on the VM's network that
   gives each name an address of its own; endpoints as accepting sinks; per-request lists of file changes
   and connections, by name where the service looked one up, from the runner.
3. `pbt-dsl`: `endpoint` in the `service` block; effect `expect` lines; path patterns with `{…}`,
   `{any}` and `...`; `{any}` in text patterns; contents matching; the closed-world pairing and the `effect`
   violation. In the lexer, parser, checker, formatter and interpreter.
4. `crates/pbt`: refuse effects with `--no-isolation`; report unaccounted effects, unmatched lines and
   contents differences.
5. `corpus/attachments/attachments.pbt`, `crates/pbt-corpus/tests/attachments_vm.rs`, and the acceptance
   comparison of a failure's effects with `expected.json`.
6. `docs/language.md`.

New open questions if accepted: what is sent on a connection and what an endpoint answers; invariants over
the environment; allowances; contents that are not text, and partial matches of text. The open question on
effect expectations is settled and removed.
