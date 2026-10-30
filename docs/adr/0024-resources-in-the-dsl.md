# 0024. Resources in the DSL

- **Status:** Proposed
- **Date:** 2026-10-29
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0013](0013-run-configuration.md), [0014](0014-command-line-interface.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md), [0019](0019-check-invariants-after-every-action.md),
  [0020](0020-time-in-the-dsl.md), [0021](0021-effects-in-the-dsl.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer)

## Context

ADR 0011 lists "resource bounds and timeouts" among what the language must express, and ADR 0004 lists
"resource bound" and "timeout" among the kinds of violation. ADR 0019 expected resource bounds to be
invariants: rules that hold after every action and that the framework checks from outside the service,
without a request. Nothing measures or limits resources yet. The guest agent puts the service in no cgroup,
and the runner stops waiting for a response after a fixed 5 s (`pbt-runner`'s `IO_TIMEOUT`), the same for
every request.

The corpus entry [`canvases`](../../corpus/canvases/SPEC.md) needs both resources this record covers: the
time a request takes and the memory the service needs. A canvas holds three bytes for every pixel, so a
request of a few bytes can make the service hold megabytes or work through millions of pixels. SPEC.md
bounds both:

- A `PUT` or fill that succeeds touches every pixel and is answered within 100 ms; every other request,
  including a `PUT` or fill the service refuses, within 50 ms.
- When a `PUT` creates a canvas, the service reports it to an analytics service, as a service reports to
  PostHog: in the background, without making the response wait, and within 50 ms of the request.
- The service works within a limit on its memory, at every moment: 2 MiB more than when it became ready,
  plus 3 bytes for every pixel of every canvas, counting the canvases before or after the request it is
  handling, whichever are more, and once the request is done, those after it.

Its seven planted bugs answer every request correctly, so a specification that checks only responses passes
them all:

- `slow-miss`: a read of a canvas that does not exist retries the lookup for 250 ms before answering 404;
- `backtracking-name`: `PUT` checks the name with a regular expression that backtracks exponentially on a
  long word followed by a character outside the rule;
- `slow-fill`: fill sets the pixels one at a time;
- `batched-capture`: events are queued and sent in a batch 250 ms after the first of them;
- `undo-history`: fill keeps a copy of the pixels from before the fill;
- `delete-keeps-pixels`: `DELETE` moves the canvas to a trash that is never emptied;
- `fill-copies`: fill builds the colours of the whole canvas before copying them in, so for a moment it
  holds the canvas twice, and afterwards holds nothing extra.

The time a request may take belongs to the request and its outcome: a lookup and an export differ by orders
of magnitude, a refusal should be quicker than the work it refuses, and a request on a large value may take
longer than one on a small one. The time of an outbound call belongs to the request that causes it in the
same way. But ADR 0021 counts an effect only if it has happened by the time the service answers; what the
service does after it answers lands in the next action, and was left out of scope there. A call made in the
background is exactly that, so `canvases`' correct version would fail ADR 0021's closed world whenever its
event arrives after its response. The same holds for files: a write-behind cache answers first and writes
later. [`attachments`](../../corpus/attachments/SPEC.md) allows that now, within 100 ms of the request, and
gains a bug that only a bound on a file catches:

- `write-behind`: `PUT` keeps the value in memory, where reads see it, and writes its file 500 ms later.

Under ADR 0021 alone, the correct version would be allowed to write late by nothing, and `write-behind`
would be caught for writing after the response at all, not for writing too late.

Memory is harder to state precisely than time. "The service's memory" means nothing until it says what is
counted, at which moment or over which period, and from where. And what a black-box framework can measure
of it mostly reflects how the service's runtime manages memory rather than what the service needs:

- **Garbage-collected runtimes** (Go, the JVM, Node) keep garbage until a collection, and size their heap by
  policy: Go lets it grow to twice the live data by default, and the JVM rarely returns it. What such a
  service holds after an action depends on where the collector happens to be.
- **Allocators keep freed memory** (glibc's arenas, Python's small-object arenas, fragmentation), so what a
  service holds ratchets up to a high-water mark and rarely comes down after a delete.
- **Lazy initialisation** (imports, compiled code, caches, pools) happens once, on whichever request comes
  first.

A bound on what is measured needs slack for all of this, so much that it catches only large leaks. What
matters in production is different: services run under a memory limit, and the question is whether they
keep working within it. A limit counts the moment the service needs the most, and lets the kernel reclaim
what can be reclaimed before it decides.

And the memory bound cannot be a fixed number: the number of canvases has no limit, so neither has the
memory a correct service needs. It has to be written in terms of the model, which the language cannot do
yet. It has no multiplication and no unit for an amount of memory.

Several facts about the environment shape the meaning:

- A service's own footprint when it is ready depends on its runtime and image, not on its behaviour: tens
  of MiB for Python, hundreds for a JVM.
- The service's filesystem is an overlay whose upper layer is a tmpfs in the guest's memory (ADR 0007).
  Files the service writes are therefore memory to the kernel, which it cannot reclaim, as the guest has no
  swap. They are already checked as effects (ADR 0021).
- cgroup v2 limits a group's memory with `memory.max`, which counts everything charged to the group: its
  processes' anonymous memory, the page cache of files they read and write, tmpfs files and some kernel
  memory. At the limit, the kernel first reclaims what it can (the page cache, and memory an allocator has
  marked free with `MADV_FREE`), and if that is not enough, kills the group's processes and counts it in
  `memory.events`. Lowering `memory.max` below what the group holds does the same at once.
- Every test case restores the same saved VM (ADR 0007), so the service starts each one with the same
  memory. Time cannot be expected to repeat: it depends on the host's load, the guest's scheduling and how
  fast restored memory is paged in.
- The runtime already replays a shrunk failure three times before reporting it. If a replay passes, it
  reports the failure as nondeterministic instead of as a violation (ADR 0008).
- During a request, the model's time stands still (ADR 0020). The time a request takes is real time, not
  `now`.
- The service's outbound connections are seen on the host, by the VM's network (ADR 0021), so the moment an
  outbound request arrives and the moment the framework's own request was sent can be read from one clock.

This record decides how a specification states bounds on time, for the response and for the service's
outbound calls and files, and on memory, and what each one means. `canvases` is written out in full as the
worked example (ADR 0011).

## Options considered

1. **Which resources.**
   - (a) **The time each request and each of its effects takes, and the memory the service needs.** These
     are what `canvases` needs, and what a reader of a service's documentation expects to find bounded.
   - (b) As (a), plus CPU time per request. CPU time is less sensitive to the host's load than real time.
     But it does not count waiting, so `slow-miss`, which sleeps, does not show in it. It is the remedy if
     real time turns out too noisy, and can be added later.
2. **Where the time a request may take is stated.**
   - (a) One bound for every request: an invariant over a built-in `elapsed` (`elapsed <= 100ms`), or a
     limit in the `service` block. Too coarse. Operations differ by orders of magnitude, so one bound is
     either too loose for most of them or too tight for some, and the exceptions become the rule.
   - (b) On the request line: `request http GET "/…" on api within 50ms`. One bound per operation, but
     the request line comes before the rules, so every outcome of the operation gets the same bound: a
     refused `PUT` is allowed as long as one that allocates a canvas.
   - (c) A condition in `where`, after a rule's `expect` line: `where elapsed <= 100ms`. Per rule, but it
     needs a built-in value that means something only there, and as a condition checked after the
     response it cannot stop the framework from waiting.
   - (d) **A field of a rule's `expect` line:** `expect status 204, within 100ms`. The bound is part of the
     outcome the rule describes, beside the status and the body, so each rule has its own: a refusal
     within 50 ms, the work it refuses within 100 ms. The bound is an expression, so it can depend on the
     arguments and the state (`within 10ms + 1ms * count(store)`), and on values bound from the response.
     It is also the request's **timeout**. The rule that applies is decided by `when`, on the state before
     the request, so the framework knows the bound before it sends, waits that long and no longer: a
     request that would take 45 s costs 50 ms. Only a bound that reads a value bound from the response
     cannot be known in advance; it is checked once the response is read. A field left out is not checked,
     as for `status` and `body`.
3. **The time of an effect, and when it may happen.**
   - (a) As ADR 0021: an effect must have happened by the response, and has no bound of its own. A call the
     service makes in the background cannot be specified, and an event batched for seconds after the
     response is seen only if the next action happens to come late enough.
   - (b) A grace period for every action: effects that happen up to some time after the response still
     count. Too coarse, for the reason of option 2a, and it makes every action wait.
   - (c) **`within` on an effect line, as on the response's:** `expect http POST "/capture" on
     "analytics.test:80" with body {…}, within 50ms`. Measured from the same moment as the response, the
     start of the request, to the outbound request received in full, or for `expect connection` to the
     connection opened. A line with a bound may be matched after the response, until its bound has passed:
     the framework keeps the action open until every such line has been matched or its bound has passed,
     and only then goes on. A line without a bound keeps ADR 0021's meaning. The wait is as long as the
     service takes, never longer than the bound. File lines take a bound too. The agent compares the files
     before and after a request, and does not see when a file changed, so after the response the framework
     **polls**: it asks the agent to compare again, one check after another, until every file line with a
     bound is matched or its bound has passed. A file's time is when the first check that saw it in the
     state the line expects was sent, measured on the host as everything else is. It can be late by one
     check, a vsock round trip and a walk of the files the service changed, which the overlay's upper
     layer keeps small. Nothing in the guest changes.
   - (d) As (c), but with files timed in the guest by fanotify (ADR 0007 names it as one way to observe
     files). It gives the moment of every write. But its timestamps come from the guest's clock, which the
     framework sets to the model's `now` (ADR 0020), so they must be converted to the host's clock with an
     offset measured over vsock, and the agent gains a second way to observe files beside the one ADR
     0021 uses. Polling is precise enough for bounds of tens of milliseconds; fanotify can replace it if
     a bound needs more.
4. **What a memory bound means.**
   - (a) A bound on the memory the service holds after each action, measured (its anonymous memory, from
     what it held when ready). Repeatable, since every test case starts from the same VM, but it measures
     the runtime's management of memory: garbage not yet collected, memory the allocator kept, lazy
     initialisation. A bound needs slack for all of it, and catches only leaks larger than that.
   - (b) The average over time. A request-response service has no natural period to average over: between
     actions, the average would depend on how soon the framework sends the next request, which is the
     framework's choice, not the service's.
   - (c) The peak during an action, measured. The action is a natural period, but cgroup v2's peak counts
     the page cache too, so reading a large file looks like needing it, and sampling the anonymous memory
     misses spikes shorter than the sampling interval.
   - (d) The change in held memory since the previous action, bounded per action. Freed memory the
     allocator keeps passes, as a change of 0. But the noise is per action, megabytes when a collector
     grows its heap, so each action needs that much slack, and a leak smaller than the slack passes every
     action however long the test case runs: the slack adds up. A bound on the level allows its slack
     once, so a leak's growth adds up against it.
   - (e) **A limit the service must work within, at every moment.** The framework sets the service's
     cgroup's `memory.max` from the bound, and the service fails if the kernel kills it for needing more.
     It covers the moment of most need, so a spike inside a request counts, without sampling and without a
     period to choose. Before it kills, the kernel reclaims what can be reclaimed, so the page cache does
     not count, nor memory that the allocator marked free, nor garbage of a collector that collects when
     memory runs short. It is the question production asks of a service: does it keep working within its
     limit? What a limit cannot tell apart is memory the service keeps but does not need, if its runtime
     neither gives it back nor collects it under pressure; that counts.
5. **Where the memory bound is stated.**
   - (a) **A line of an `invariant`: `memory <= <size>`.** ADR 0019's expectation, using only what the
     language has: an invariant is a list of conditions that hold throughout, and `now` is already a
     built-in that invariants read (ADR 0020). The bound is an ordinary expression over the model:
     `memory <= 2MiB + 3B * (sum of width[n] * height[n] for each n in width)`, read as "the service's
     memory stays at most this". `memory` is not a value that is measured and compared, so it is allowed
     only in this form: on the left of `<=`, alone on its line. Anything else (`memory >= …`, `memory` in
     an `or`, in a `where` or in arithmetic) is an error before anything runs.
   - (b) A limit in the `service` block (`max_memory = 64MiB`). The `service` block cannot read the model,
     so `canvases`' bound cannot be written, and it mixes what the service must do into how it is set up
     (ADR 0013).
   - (c) A construct of its own, such as `limit memory to …`. A new keyword for what an invariant line
     already says.
6. **How the limit follows the model.**
   - (a) Fixed for the run: the bound must not read the model. Simple, and it suits runtimes that read
     their limit once, when they start. But `canvases` cannot be bounded, and nothing a service keeps
     after a delete is found.
   - (b) **Set before each action, and again when it ends.** During an action, the limit is the bound on
     the state before the action or after it, whichever is larger: a correct `PUT` allocates its canvas
     before the model has it, and a correct `DELETE` holds its canvas until it frees it. The state after
     is computed from the rule's `afterwards` lines, which the framework knows before it sends; when they
     read a value bound from the response, the state after is not known yet, and the limit during that
     action is the VM's memory. When the action ends (its response read and its bounded effects matched),
     the limit becomes the bound on the state after. If the service still holds more, the kernel reclaims
     what it can and kills it if that is not enough, so memory kept after a delete is found at the delete.
     What it costs: a runtime that reads its limit only when it starts (the JVM's heap ergonomics, Go's
     `GOMEMLIMIT`) does not follow, and a runtime that keeps garbage or freed memory without giving it
     back under pressure needs room for it in the bound, or a bound that does not read the model.
7. **What the limit counts, and from where.**
   - The limit counts everything charged to the cgroup; `memory.max` offers no choice. Measured from what
     the service needed when it became ready: once it is ready, the agent asks the kernel to reclaim what
     it can (`memory.reclaim`), and takes what remains as the baseline, before the VM is saved. The limit
     is the baseline plus the bound. A bound then states what the service's behaviour costs, and the same
     specification fits another runtime with a different constant.
   - (a) Files on the tmpfs count, since the kernel cannot reclaim them. A service that writes files needs
     them in its bound, written out in the model, and `attachments` would need its values' sizes in a
     memory bound.
   - (b) **The overlay's upper layer moves to a disk**, so files the service writes are page cache, which
     the kernel writes back and reclaims under the limit. The disk is reset with the VM: the host keeps the
     disk image saved with the VM's state, and gives each test case a copy-on-write clone of it (`clonefile`
     on APFS, a reflink on Linux), which costs no copy. File effects are observed as before, by comparing
     the upper layer (ADR 0021). It changes how ADR 0007's guest is set up.
8. **How the time of a request is measured.**
   - (a) In the guest, by the agent, from the request reaching the service's socket to the end of the
     response. Excludes the vsock and the host's scheduling. But the agent forwards bytes and does not know
     where an HTTP response ends, and without isolation there is no agent.
   - (b) **On the host, by the protocol adapter**, from the first byte of the request sent to the last byte
     of the response read. It includes a vsock round trip, well under a millisecond, and means the same
     with and without isolation.
9. **Amounts of memory and multiplication.**
   - (a) Integers of bytes: `memory <= 2097152 + 3 * pixels`. The unit is a convention the reader has to
     know, as ADR 0020 found for integers that stand for time.
   - (b) **A type for amounts of memory, with units, as ADR 0020 made durations.** A size is written as a
     whole number and a unit: `B`, `KiB`, `MiB` or `GiB`. Binary units only: `MB` means 1,000,000 bytes to
     some readers and 1,048,576 to others. Sizes add, subtract and compare with sizes, and mixing them with
     integers is an error before anything runs. And `*` joins the language: integers multiply, and a size
     or a duration multiplied by an integer is a size or a duration. ADR 0020 left multiplying durations
     out until something needed it. `canvases`' memory bound needs it, and so does a time bound that grows
     with an argument (`within 10ms + 1ms * count`).
10. **Noise.** A bound that fails once on a loaded host must not become a reported violation, and shrinking
    must not end on a case that fails only sometimes. Shrinking keeps a smaller case when it fails the same
    way, with the same kind of violation and the same check (ADR 0008), so it pushes a time or memory
    failure towards its threshold: the smallest canvas whose fill still takes more than 100 ms. That is
    where noise decides. A candidate kept because it failed once by chance leaves a case below the real
    threshold, and the three confirmation replays then report the bug as nondeterministic, though a slightly
    larger case fails every time.
    - (a) The bound as written, and the confirmation replays the runtime already does. A case that exceeds a
      bound only by chance is reported as nondeterministic, not as a violation. But so is a real bug whose
      shrunk case lies at the edge, which for time bounds is the usual case.
    - (b) **As (a), and when confirmation fails, step back along the shrink path.** The runtime keeps the
      cases shrinking accepted, in order. If the shrunk case does not fail in every confirmation replay, it
      replays the cases before it, from the smallest up, and reports the first that fails in every replay,
      with how far it had to step back. Only if none does is the failure reported as nondeterministic. It
      costs a few replays, only when confirmation fails, and nothing during shrinking.
    - (c) Keep a candidate during shrinking only if it fails in k replays. Robust, but it multiplies the cost
      of every shrink step for the failures whose test cases are already the most expensive.
    - (d) Keep a timeout candidate only if it exceeds its bound by a margin, such as half again. It moves the
      shrunk case away from the edge, but a memory limit says only that it was exceeded, not by how much,
      and the margin is a second bound the specification does not state.
    - (e) A tolerance the framework adds to every bound when it checks one. The specification would no
      longer say what is checked.
    - (f) Measure each request several times and keep the smallest. A request changes the service's state,
      so it cannot be repeated.

    In every option, the bound is the one the specification states, and the author leaves the headroom the
    service needs.
11. **Without isolation** (`pbt run --no-isolation`, ADR 0014).
    - (a) Refuse every specification with a resource bound, as ADR 0020 and ADR 0021 do for time and
      effects.
    - (b) **Refuse one with a memory bound, and run one with `within` on its responses.** A plain process
      has no cgroup to limit. The time of a request is measured on the host, the same way in both runners
      (option 8). Effect lines, with or without `within`, are refused without isolation already (ADR 0021).

## Decision

1a, 2d, 3c, 4e, 5a, 6b, 7b, 8b, 9b, 10b, 11b, if accepted.

### `canvases` in the proposed syntax

```text
// Named canvases of pixels, over HTTP with JSON bodies.
service canvases {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}", "--analytics", "http://analytics.test/capture"]
  port api = 8080
  ready_timeout = 10s
}

// The size and the colour of every canvas.
state width = empty map
state height = empty map
state colour = empty map

random names = earlier names or text matching /[a-z0-9]{1,8}(-[a-z0-9]{1,8}){0,2}/
// Names the service must refuse: a word and a character outside the rule.
random invalid_names = text matching /[a-z0-9]{1,40}[!._]/
random sides = integer between 1 and 2048
random coordinates = integer between 0 and 2047
random colours = text matching /#[0-9a-f]{6}/

// At every moment, the service needs 3 bytes for every pixel of every canvas, and at most 2 MiB more.
invariant memory_follows_canvases {
  memory <= 2MiB + 3B * (sum of width[n] * height[n] for each n in width)
}

// A PUT or fill that succeeds touches every pixel of a canvas. Everything else is quick.
action put(name from names, w from sides, h from sides) {
  request http PUT "/canvases/{name}" on api with body {"width": w, "height": h}
  when name in width -> expect status 200, body {"width": w, "height": h}, within 100ms
  // A new canvas is reported in the background, without making the response wait.
  otherwise          -> {
    expect status 201, body {"width": w, "height": h}, within 100ms
    expect http POST "/capture" on "analytics.test:80" with body {"event": "canvas_created", "name": name}, within 50ms
  }
  afterwards width[name] becomes w
  afterwards height[name] becomes h
  afterwards colour[name] becomes "#ffffff"
}

action put_invalid(name from invalid_names) {
  request http PUT "/canvases/{name}" on api with body {"width": 1, "height": 1}
  expect status 400, body {"error": "invalid_name"}, within 50ms
}

action fill(name from names, c from colours) {
  request http POST "/canvases/{name}/fill" on api with body {"colour": c}
  when name not in width -> expect status 404, body {"error": "not_found"}, within 50ms
  otherwise              -> {
    expect status 204, within 100ms
    afterwards colour[name] becomes c
  }
}

action get(name from names, x from coordinates, y from coordinates) {
  request http GET "/canvases/{name}/pixels/{x}/{y}" on api
  when name not in width                     -> expect status 404, body {"error": "not_found"}, within 50ms
  when x >= width[name] or y >= height[name] -> expect status 404, body {"error": "not_found"}, within 50ms
  otherwise                                  -> expect status 200, body {"colour": colour[name]}, within 50ms
}

action delete(name from names) {
  request http DELETE "/canvases/{name}" on api
  when name not in width -> expect status 404, body {"error": "not_found"}, within 50ms
  otherwise              -> {
    expect status 204, within 50ms
    afterwards name not in width
    afterwards name not in height
    afterwards name not in colour
  }
}
```

How each bug is caught, at the last step of its minimal case:

| Bug | Minimal case | Violation |
|---|---|---|
| `slow-miss` | `get` of a name never put | `timeout`: no response within 50 ms; it would take 250 ms |
| `backtracking-name` | `put_invalid` with a word of about 21 characters and `!` | `timeout`: none within 50 ms; it grows fourfold with every two characters |
| `slow-fill` | `put` of a large canvas, then `fill` | `timeout`: none within 100 ms; 0.4 s for 2048 by 2048 pixels |
| `batched-capture` | `put` of a new canvas | `timeout`: no request to `analytics.test:80` within 50 ms; it arrives after 250 ms |
| `undo-history` | `put` of a large canvas, then `fill` | `resource`: killed during the fill, needing the canvas twice against a limit of once plus 2 MiB |
| `delete-keeps-pixels` | `put` of a large canvas, then `delete` | `resource`: killed at the end of the delete, when the limit falls to 2 MiB and the trash still holds the canvas |
| `fill-copies` | `put` of a large canvas, then `fill` | `resource`: killed during the fill, at the moment it holds the canvas twice |

`fill-copies` holds nothing extra once the fill is done, so a bound on what the service holds after each
action would not see it. `undo-history` keeps its copy, so it would; under the limit, both fail at the
moment the copy is made.

In `attachments`, the file lines gain the bound SPEC.md now gives, such as
`expect file created at "/data/{any name}", contents value, within 100ms` in `put`. Its `write-behind` bug
is caught at `put a ""`: no file in `/data` within 100 ms; it appears after 500 ms. The correct version
writes before it answers, so the first check after the response finds every file, and no action waits.

`canvases`' correct version's event often arrives after its response, which ADR 0021 alone would report as
an effect of the next action. With `within`, the action waits for it, a few milliseconds.

`sides` favours its upper end (ADR 0018), so large canvases are drawn early. Shrinking makes them as small as
still fails, which depends on the machine for the time bugs; `expected.json` records sizes large enough to
fail on any.

### New elements

- **`within <duration>`** is a field of an `expect` line for the response, after `status` and `body`: the
  longest the request may take, from the first byte of the request sent to the last byte of the response
  read, measured by the framework on the host. The duration is an expression over the arguments, the
  state before the action and, like a `where` condition, the values the line binds. A duration that is not
  positive is a mistake in the specification. Left out, the time is not checked.
- **It is the timeout.** Before sending, the framework finds the rule that applies, as it already does to
  know the expected outcome. If that rule's bound reads no value bound from the response, the framework
  waits that long and no longer; when it has passed, the request is a `timeout` violation, reported with
  the bound, the response is not checked, and the test case ends there. A bound that reads a bound value
  is checked when the response has been read, and a response later than the bound is a `timeout`
  violation too.
- **`within` on an effect line.** `expect http …` and `expect connection …` lines take `within <duration>`
  as their last field, after a comma, as the response's line does. It is the longest from the first byte
  of the action's request sent to the outbound request received in full, for `expect http`, or to the
  connection opened, for `expect connection`, measured on the host by the VM's network. A line with a
  bound may be matched after the response: the framework ends the action only when every such line has
  been matched or its bound has passed, and pairs effects with lines then (ADR 0021's closed world). One
  whose bound passes unmatched is a `timeout` violation, naming the line; an effect it would have matched
  that arrives later is not waited for. A line without a bound must be matched by the response, as in
  ADR 0021.
- **`within` on a file line.** `expect file created …`, `changed …` and `deleted …` take `within` in the
  same place, with the same meaning, measured to the moment the file is in the state the line expects,
  contents included. After the response, the framework asks the agent to compare the files again, one
  check after another, until every file line with a bound is matched or its bound has passed. A file's
  time is when the first check that saw it so was sent; it can be late by one check. A file line without
  a bound is checked once, after the response, as in ADR 0021.
- **Without a bound**, or with one that reads a bound value, the framework waits up to 5 s, as now. That
  limit is the framework's, not a statement about the service, but a request that exceeds it is a
  `timeout` violation as well.
- **`memory <= <size>`**, as a line of an `invariant`, is a limit the service must work within at every
  moment: it never needs more memory than the size, beyond what it needed when it became ready. `memory`
  is allowed nowhere else, and in no other form; it is a reserved name, as `now` is. The size is an
  expression over the model. Several such lines make the smallest of them the limit.
- **How it is enforced.** The agent runs the service in a cgroup of its own. Once the service is ready, it
  asks the kernel to reclaim what it can, and takes what the cgroup still holds as the baseline, before the
  VM is saved. Before each action that sends a request, the framework sets the cgroup's `memory.max` to the
  baseline plus the bound on the state before the action or after it, whichever is larger; the state after
  is computed from the rule's `afterwards` lines, and when they read a value bound from the response, the
  limit for that action is the VM's memory. When the action ends, with its response read and its bounded
  effects matched, the limit becomes the baseline plus the bound on the state after. An action without a
  request sets the limit to the bound on its state after. The limit counts everything the cgroup is
  charged; before it is reached, the kernel reclaims the page cache and memory marked free.
- **The service's files are reclaimable.** The overlay's upper layer is a disk, not a tmpfs, so the files
  the service writes are page cache. Each test case gets a copy-on-write clone of the disk saved with the
  VM's state.
- **The `resource` violation.** If the kernel kills the service for needing more than its limit (counted in
  the cgroup's `memory.events`), the action is a `resource` violation, and the test case ends there. The
  report gives the invariant, the limit, when it was exceeded (during the action, or when its limit fell at
  its end), and the values of the model the bound read, such as "`memory_follows_canvases`: killed during
  `fill`, needing more than 14.0 MiB (`width["a"]` 2048, `height["a"]` 2048)". A response that is wrong is
  reported as a `response` violation first, as now; a service that answers under memory pressure with an
  error rather than being killed fails on its response.
- **Sizes** are a type: an amount of memory, written as a whole number and a unit, `B`, `KiB`, `MiB` or
  `GiB`, as in `2MiB`. Sizes add, subtract and compare with sizes. Mixing a size with an integer, a
  duration or a time is an error before anything runs. There is no conversion with `as` yet: no service
  sends a size.
- **`*`** multiplies: integer by integer, and a size or a duration by an integer, in either order. It binds
  more tightly than `+` and `-`, and less tightly than `as`. Leaving the 64-bit range is a mistake in the
  specification, as for `+`.
- **Confirming a shrunk failure.** The runtime keeps the cases shrinking accepted, in the order it accepted
  them. The shrunk case is replayed three times, as now. If any replay does not fail the same way, the
  runtime replays the accepted cases before it, from the smallest up, three times each, and reports the
  first that fails in every replay, saying how many steps back it is from the smallest. Only if none does
  is the failure reported as nondeterministic, with the shrunk case. This holds for every kind of
  violation, not only `timeout` and `resource`; a failure that confirms at once is reported as now.
- **Without isolation.** A specification with a memory bound is refused with exit code 2: "`canvases.pbt`
  bounds memory, which needs a VM to limit; run it without `--no-isolation`". One with `within` on its
  responses runs, and measures the time of a request the same way.

### Out of scope

- CPU time, totals over a run, and the number of CPUs the service is given.
- An allowance for one operation larger than the limit for the rest, such as an export that may need
  200 MiB while it runs. The invariant's limit applies to every action.
- **Leaks smaller than the slack.** A leak shows under the limit only once it has grown past the bound's
  slack within one test case. Finding small leaks needs repetition: replaying a cycle of actions that
  returns the model to the same state, such as a put and a delete, many times, and looking for growth from
  one round to the next. The noise of collectors and allocators does not grow with the rounds; a leak does.
  That is a framework mechanism of its own, not a line in a specification, and is left for a later record.
- Memory a runtime keeps without needing it and without giving it back under pressure. It counts against
  the limit, so such a service needs room for it in the bound, or a bound that does not read the model.
- The size of a text, which a store of text values needs for its memory bound. `canvases` holds no text.
- Effects after the response without a bound, which keep ADR 0021's meaning.
- Timing file effects in the guest (option 3d), until a bound needs more precision than polling gives.
- A time bound written once for several rules or actions. Each rule that wants one states it, until the
  language can name a value once (an open question of its own).
- Bounds on how time or memory grow with the size of the input, rather than bounds at each step.

## Consequences

- `canvases` can be specified and all seven bugs caught, but only in a VM, as with `sessions` and
  `attachments`: it bounds memory. A specification that bounds only the time of its responses runs with
  plain processes too.
- A reader finds how long a request may take on the line that says what it must answer, so a refusal and
  the work it refuses can have different bounds. An action whose rules share one bound repeats it in each.
  The framework's fixed 5 s stays only as the limit for requests that state none.
- A time bound is also a timeout, so a request that would hang or run for minutes costs only its bound, in
  every test case and every shrink attempt.
- A service may make an outbound call or write a file after it answers, and a specification can say how
  soon. This is the part of ADR 0021's "effects of work the service does after it answers" that has a
  deadline; work in the background with no deadline stays out of scope. Lines without `within` keep ADR
  0021's meaning, so no existing specification changes.
- An action waits after its response only while a bounded effect line is unmatched. A service that does
  everything before it answers pays one more check of its files, and only in actions with a bounded file
  line.
- A memory bound says what the service needs, at its worst moment, in the terms production uses: a limit.
  It is not a measurement compared after the fact, so there is no reading to time and no period to choose,
  and a spike inside a request counts as much as memory kept between requests.
- A memory bound is written in terms of the model, so it holds however many canvases a test case makes, and
  states what each one may cost. A fixed limit is the same expression without the model.
- Correct services must not hold more than the bound even briefly. `canvases`' correct version fills a
  canvas a row at a time and frees a replaced canvas before allocating the new one; its first version did
  neither, and is now the bug `fill-copies`.
- Runtimes that read their limit only when they start, and runtimes that keep memory without giving it back
  under pressure, fit a fixed bound better than one that follows the model.
- `invariant` keeps ADR 0019's meaning, a rule that holds throughout, and gains what ADR 0019 expected of it
  for memory. Time is not an invariant, because it is a property of one request, not of the state.
- A time or memory failure is reported at a size that fails reliably, slightly above its threshold, rather
  than at the edge where it fails only sometimes. A failure that is nondeterministic at every size it was
  shrunk through is still reported as such.
- Time bounds depend on the machine. The corpus' bounds must be far from what the correct service takes
  (about 1 ms in `canvases`, against 50 and 100 ms) for `devbox run test-vm` to stay reliable on a loaded
  host.
- The guest changes: a cgroup for the service, and the overlay's upper layer on a disk, cloned for each test
  case, in place of a tmpfs (ADR 0007). Every action that sends a request costs two writes of `memory.max`,
  in the agent messages it already sends.
- ADR 0004's "resource bound" violation kind is written `resource`, and its "timeout" `timeout`, in reports
  and in `expected.json`.
- The open question on resource measurement precision is narrowed to how noisy time is in a VM: memory is
  limited, not measured.

Work, once accepted:

1. Guest agent (`guest/agent`, `pbt-agent-proto`): mount cgroup v2 and run the service in a cgroup of its
   own; once it is ready, reclaim and take the baseline; set `memory.max` when asked; report kills from
   `memory.events`. Mount the overlay's upper layer from a disk.
2. `pbt-vm` and the VM drivers: a writable disk for the upper layer, saved with the VM's state and cloned
   copy-on-write for each test case; the memory limit before and at the end of every action.
3. `pbt-http` and the runners: a timeout per request, measured from the first byte sent to the last byte
   read, in place of the fixed `IO_TIMEOUT` where the rule that applies gives one. `pbt-net`: the time each
   outbound connection opens and each outbound request is received in full, on the same clock; the runner
   keeps an action open until its bounded effect lines are matched or their bounds have passed, asking
   the agent to compare the files again, one check after another, while a bounded file line is unmatched.
4. `pbt-dsl`: the `within` field, on response and effect lines; sizes and their literals; `*`;
   `memory <= <size>` in invariants, and the reserved name; the `timeout` and `resource` violations. In the
   lexer, parser, checker, formatter (including where a long line breaks before `within`) and interpreter.
5. `crates/pbt`: refuse a memory bound with `--no-isolation`; report timeouts and resource violations with
   their bounds, and how far confirmation stepped back.
6. `pbt-runtime` (`search.rs`): keep the cases shrinking accepted, and step back along them when the shrunk
   case does not confirm.
7. `corpus/attachments/attachments.pbt`: `within 100ms` on its file lines, and a test of `write-behind` in
   `attachments_vm.rs`.
8. `corpus/canvases/canvases.pbt` with its analytics destination, `crates/pbt-corpus/tests/canvases_vm.rs`,
   the acceptance comparison of a failure's resource with `expected.json`'s `at_most` and `at_least`, and
   the `test-vm` script. Before the corpus' bounds are final, measure the time of each operation and the
   memory of the correct variant in VMs, under `test-vm`'s parallelism, including the first request after a
   restore.
9. `docs/language.md`.

New open questions if accepted: CPU time; an allowance for one operation above the limit; finding leaks by
repeating cycles of actions; memory runtimes keep without needing it; the size of a text; bounds on growth.
The open question on resource measurement precision is narrowed as above.
