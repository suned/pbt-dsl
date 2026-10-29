# 0021. Effects in the DSL

- **Status:** Proposed
- **Date:** 2026-10-29
- **Deciders:** project owner
- **Related:** [0003](0003-black-box-testing-over-network-protocols.md), [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0012](0012-syntax-of-the-dsl-version-1.md), [0013](0013-run-configuration.md), [0014](0014-command-line-interface.md),
  [0017](0017-test-services-that-depend-on-other-services.md), [0019](0019-check-invariants-after-every-action.md),
  [0020](0020-time-in-the-dsl.md), [open questions: DSL](../open-questions.md#dsl)

## Context

ADR 0011 lists "expected and forbidden file and network effects" among what the language must express, and
ADR 0012 sends everything a service does that is not a reply (webhooks, calls to other services) to an
effects construct rather than to `expect`. The virtualization layer can already observe both kinds of
effect (ADR 0007, criteria 2 and 4): the guest agent lists the files changed under the service's root, and
the host-side network records every outbound connection the guest attempts. A specification cannot use
either yet.

The corpus entry [`attachments`](../../corpus/attachments/SPEC.md) needs both. It stores each value in a
file of its own in `/data`, and notifies a webhook of every change before it answers. Its seven planted bugs
all answer every request correctly, so a specification that checks only responses passes them all:

- `stray-log`: every `PUT` also appends to `/tmp/attachments.log`;
- `unescaped-key`: a key with a `/` writes into a directory below `/data`, or above it;
- `read-writes`: `GET` writes the value back to its file;
- `delete-keeps-file`: `DELETE` renames the file instead of deleting it;
- `phone-home`: the first `PUT` also connects to `198.51.100.7:443`;
- `missing-notify`: `DELETE` sends no notification;
- `notify-unchanged`: a `PUT` of the value the key already has sends a notification.

This record decides the syntax and meaning of effects, scoped to what `attachments` needs, with
`attachments` written out in full as the worked example (ADR 0011).

Three facts about the observations shape it. The agent reports changes since the guest booted, as paths
with a kind of change (created, modified, deleted) and without contents. A file that is created and then
removed before the agent is asked does not appear. And the network records the destination of each
connection, but not what is sent on it.

ADR 0019's consequences expected that effects, "when they are designed, are invariants in this sense: the
framework sees them from outside the VM, without a request." That was an expectation, not a decision, and
option 1 below revisits it.

## Options considered

1. **Where effects are stated.**
   - (a) **As invariants over the environment**: conditions on the files and connections, checked after
     every action, such as "the data directory holds as many files as the store has keys". This fits ADR
     0019's expectation, and suits rules about the state of the disk. But most of `attachments`' rules are
     about what one request did: a `GET` writes nothing, a change notifies once, an unchanged `PUT`
     notifies nobody. An invariant would have to name the action that just ran and which of its rules
     matched, which the action already knows.
   - (b) **In the action, next to `expect`, per rule.** An effect is part of the outcome of a request, as the
     response is: which rule applies decides both. `put`'s "new key" rule creates a file and notifies, its
     "same value" rule does neither. The reader finds everything a request does in one place.
   - (c) Both. Invariants over the files on disk would catch `delete-keeps-file` a second way, but every
     bug in `attachments` is caught by (b) alone, and a second construct can come when a service needs
     it.
2. **What an action that states no effect is allowed to do.**
   - (a) **Open world**: only the effects stated are checked, and anything else is allowed. Existing
     specifications mean what they did. But `stray-log`, `phone-home` and `read-writes` are caught only if
     the author thought to forbid each, which is what a specification that has to be reviewed should not
     depend on.
   - (b) **Closed world**: the effects a rule states are **everything** the request did. A file change or a
     connection that no line accounts for is a violation, and so is a line that nothing matched. An action
     that states no effects has none. This is how `expect` already treats a JSON object, which matches
     only one with exactly those fields unless it ends with `...` (ADR 0015). The reviewer reads the
     effects as a complete list. Existing specifications gain "writes no files and connects nowhere" for
     every action, which kv-store, accounts and sessions meet.
   - (c) Closed world with allowances declared once for the service, such as "may write anywhere in
     `/var/log`", for files a service changes as a matter of course (logs, caches). Useful, but no corpus
     entry needs one yet, and an allowance is easy to add to (b) later; it is harder to take one away.
3. **How a file is named.** The service often chooses the name, as `attachments` does.
   - (a) **A file directly in a directory, with any name** (`a file in "/data"`), or **a path**
     (`file "/data/index"`). The first matches any one file whose parent is that directory, not a
     directory below it, which is what catches `unescaped-key`.
   - (b) Patterns over paths (`"/data/*.blob"`, `"/data/**"`). More precise, but a second pattern language
     next to the regular expressions of `text matching`, and `attachments` does not need it.
   - (c) Binding the name the service chose, like `any` in a response (`creates a file any f in "/data"`),
     so a later action can say which file it deletes. Stronger, but `attachments`' bugs do not need it,
     and it adds state that holds paths.
4. **Where the service's outbound connections may go.** A connection must have a destination, and the
   service must be told it.
   - (a) **An endpoint declared in the `service` block** (`endpoint webhook`). The framework chooses its
     address on the VM's network, and a `command` or `env` string names it as `"{webhook}"`, as ports are
     named (ADR 0013). An action states `connects to webhook`. A connection to anywhere else is never
     stated by any action, so the closed world forbids it.
   - (b) Literal addresses in the specification. The reviewer reads numbers instead of names, and the
     framework cannot move them.
   - (c) The full design of ADR 0017's dependencies: what the endpoint answers, its model, imitation from a
     specification. That record is still `Proposed`, and its syntax is left to a later record.
     `attachments` ignores what its webhook answers, so an endpoint here only needs to accept connections.
5. **What an endpoint answers.** It accepts every connection, reads until the service closes its side, and
   closes without answering. That is enough for a service that ignores the reply, such as `attachments`,
   and it leaves the reply to ADR 0017's imitation and to faults. A service that needs an answer cannot be
   specified yet.
6. **Without isolation** (`pbt run --no-isolation`, ADR 0014), nothing can observe effects.
   - (a) **A specification that states any effect, or declares an endpoint, is refused**, with exit
     code 2, as ADR 0020 refuses one that uses `now`. A specification that states none runs as before, and
     the report says that effects were not checked, as ADR 0013 already requires.
   - (b) Run it, and skip the effect lines. `attachments` would pass all seven bugs, and a run that says
     "no violation" when it means "could not look" is worse than one that refuses.
7. **When effects are observed.** After the response, the framework asks the agent for its list of file
   changes and the network for its connections, and compares each with the list taken before the request.
   A **baseline** is taken once the service is ready, before the VM is saved, so that what the service does
   while starting is not an effect of the first request. What the service does after it answers, such as
   work in a background thread, may land in the next action's window; specifying it is part of ADR 0020's
   open question on behaviour without a request.

## Decision

1b, 2b, 3a, 4a, 5, 6a, 7, if accepted.

### `attachments` in the proposed syntax

```text
// Named blobs on disk, with a webhook told about every change.
service attachments {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--webhook", "{webhook}"]
  port api = 8080
  endpoint webhook
  ready_timeout = 10s
}

state store = empty map

random keys = earlier keys or text matching /[ -~]{1,64}/
// Keys the service must refuse.
random long_keys = text matching /[A-Za-z0-9]{65,80}/
random values = earlier values or text

// Each value is a file of its own, directly in /data; every change is notified.
action put(key from keys, value from values) {
  request http PUT "/attachments/{key}" on api with body value
  when key not in store   -> {
    expect status 201, body ""
    creates a file in "/data"
    connects to webhook
  }
  when store[key] = value -> expect status 200, body ""
  otherwise               -> {
    expect status 200, body ""
    changes a file in "/data"
    connects to webhook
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
    deletes a file in "/data"
    connects to webhook
  }
  otherwise         -> expect status 404, body ""
  afterwards key not in store
}
```

How each bug is caught, at the step of its minimal case:

| Bug | Unaccounted for | Not seen |
|---|---|---|
| `stray-log` | created `/tmp/attachments.log` | |
| `unescaped-key` | created `/data/a/a%2F.blob` | a file created in `/data` |
| `read-writes` | modified a file in `/data` | |
| `delete-keeps-file` | created `/data/a.blob.deleted` | |
| `phone-home` | connection to `198.51.100.7:443` | |
| `missing-notify` | | a connection to `webhook` |
| `notify-unchanged` | connection to `webhook` | |

`get` states no effects, and nor do the `400` and `404` rules, so the closed world says they have none.
No line forbids `/tmp` or `198.51.100.7`: nothing allows them.

### New elements

- **Effect lines.** In an action, wherever an `expect` line can stand (alone, or in a rule's block), and
  next to it:

  | Line | Matches one |
  |---|---|
  | `creates a file in "<dir>"` | file created directly in `dir`, with any name |
  | `changes a file in "<dir>"` | file directly in `dir` whose contents or metadata changed |
  | `deletes a file in "<dir>"` | file deleted directly in `dir` |
  | `creates file "<path>"`, `changes file "<path>"`, `deletes file "<path>"` | that file |
  | `connects to <endpoint>` | TCP connection to a declared endpoint |

  Each line matches exactly one observed effect, so two connections are two lines. A line outside the rules
  applies whatever rule matched, as `afterwards` does. Paths are absolute, in the service's filesystem.
  Directories are not effects: creating `/data/a/` and a file in it is one effect, the file.
- **The closed world.** The effects of the matched rule, with the lines outside the rules, are all the
  effects the request may have. After the response, every observed effect is matched to a line, and every
  line to an observed effect. Anything left over on either side is an `effect` violation, reported with
  the unaccounted effects and the unmatched lines. An action with no effect lines has no effects. An
  action without a request (ADR 0020) has none either, and none is observed for it.
- **What counts as an effect.** The net change of the request: a file created and removed while it was
  handled, such as a temporary file renamed over another, is not seen. A file that is created and then
  changed in the same request is created. A file changed by an earlier request, or by the same test case's
  earlier requests, is changed again when its contents or metadata change.
- **Endpoints.** `endpoint <name>` in the `service` block declares an address the service may connect to.
  The framework chooses it on the VM's network. A string in `command` or `env` names it as `"{<name>}"`,
  which stands for `<ip>:<port>`. The endpoint accepts every TCP connection, reads until the service
  closes its side, and closes. Endpoint and port names share one namespace.
- **The baseline.** The framework takes the lists of file changes and connections once the service is
  ready, before the VM is saved, and observes each request against the lists taken before it.
- **Without isolation.** With `--no-isolation`, a specification with an effect line or an `endpoint` is
  refused with exit code 2: "`attachments.pbt` states effects, which need a VM to observe; run it without
  `--no-isolation`". One without them runs, and the report says that effects were not checked.
  `pbt check` and `pbt fmt` work as before.

### Out of scope

- Invariants over the environment, such as the number of files in a directory.
- Patterns over paths, files in a directory at any depth, and binding the name of a file the service chose.
- File contents, and what a service sends on a connection.
- Allowances declared once for a service (logs, caches).
- What an endpoint answers; faults; UDP and name resolution, which the guest does not provide.
- Effects of work the service does after it answers, without a request.

## Consequences

- `attachments` can be specified and all seven bugs caught, but only in a VM, as with `sessions`. Its
  acceptance test runs with `devbox run test-vm`.
- Every specification run in a VM now also checks that each request writes no files and connects nowhere.
  kv-store, accounts and sessions should meet that unchanged; if one does not, its effects are found, not
  hidden. With `--no-isolation`, they run as before.
- An action is read as a complete statement of what the request did: its response, its effects and the
  change to the model. Adding a file the service writes, such as a log, means adding a line to every action
  that writes it, until allowances exist.
- `invariant` keeps ADR 0019's meaning. Effects of a request belong to the action; invariants over the
  environment's state are left for when a service needs them.
- `endpoint` is the first part of ADR 0017's dependencies. What an endpoint answers, and whether it is
  imitated from a specification, extend this declaration rather than replace it.
- ADR 0004's "side effect" violation kind is written `effect`, in reports and in `expected.json`.

Work, once accepted:

1. Guest agent (`guest/agent`, `pbt-agent-proto`): report, for each file, enough to tell a second change to a
   file created earlier in the test case (its size, modification time and inode), not only whether a lower
   layer has it.
2. `pbt-vm` and `pbt-net`: a baseline once the service is ready; endpoints as accepting sinks, at addresses
   the framework chooses; per-request lists of file changes and connections from the runner.
3. `pbt-dsl`: `endpoint` in the `service` block, the effect lines, the closed-world match, and the
   `effect` violation. In the lexer, parser, checker, formatter and interpreter.
4. `crates/pbt`: refuse effects with `--no-isolation`; report effects and unmatched lines.
5. `corpus/attachments/attachments.pbt`, `crates/pbt-corpus/tests/attachments_vm.rs`, and the acceptance
   comparison of a failure's effects with `expected.json`.
6. `docs/language.md`.

New open questions if accepted: invariants over the environment; patterns over paths and binding a file's
name; file contents and what is sent on a connection; allowances; what an endpoint answers. The open
question on effect expectations is settled and removed.
