# 0020. Time in the DSL

- **Status:** Accepted; time is moved with `do clock advance` instead of `afterwards now becomes`, by [0039](0039-mark-an-action-s-stimulus-with-do.md); `as` becomes `seconds(…)` and `unix_seconds(…)`, by [0040](0040-make-the-dsl-s-syntax-consistent.md)
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0013](0013-run-configuration.md), [0014](0014-command-line-interface.md), [0015](0015-syntax-of-the-dsl-version-2.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md), [0019](0019-check-invariants-after-every-action.md),
  [open questions: virtualization layer](../open-questions.md#virtualization-layer)

## Context

ADR 0011 left two things out of version 1 that the form must not rule out: "time as part of the model, for
example expiry", and "commands that act on the environment rather than the SUT, such as advancing the
clock". The virtualization layer can already do the second: the guest agent sets `CLOCK_REALTIME`, and
every runtime in the guest sees it (ADR 0007, criterion 3). A specification cannot use it yet.

The corpus entry [`sessions`](../../corpus/sessions/SPEC.md) needs both. Its sessions expire, and its four
planted bugs show only after time has passed:

- `inclusive-expiry`: a session is still valid at the second it expires;
- `expired-refresh`: refresh revives an expired session;
- `refresh-from-creation`: refresh extends from the creation time, not from now;
- `sliding-get`: reading a session extends it.

To catch them, a specification has to say what the current time is in the model (`expires_at` is the time
of creation plus the lifetime), and the framework has to make time pass between requests, in steps it
chooses and can shrink. This record decides the syntax and the meaning of both, scoped to what `sessions`
needs, with `sessions` written out in full as the worked example (ADR 0011).

The language already has one way to write an amount of time: the durations of the `service` block, such as
`ready_timeout = 10s` (ADR 0013). Time in the model should use the same concept, not a second one.

Two facts from ADR 0007's spike shape the mechanics. The guest clock does not move while a state is saved,
so every restore starts at the instant of the save. Only `CLOCK_REALTIME` can be set: `CLOCK_MONOTONIC`
cannot be frozen or moved backwards.

## Options considered

1. **What times and amounts of time are in expressions.**
   - (a) Integers: `now` is whole seconds since the Unix epoch, and a lifetime is a number of seconds. They
     compare directly with the integers in a response, and no type is added. But the duration literals of
     the `service` block would mean nothing in an expression, and the unit of every integer that stands for
     time is a convention the reader has to know.
   - (b) Durations only for the passing of time (a timestep is a duration), while `now` and lifetimes stay
     integers. There are then two ways to talk about the same amount of time, and they cannot meet: a timestep
     cannot be drawn from the lifetimes drawn earlier.
   - (c) **Two types, durations and times, and integers only at the wire.** A duration is an amount of time,
     written as in the `service` block (`10s`). A time is an instant; `now` is one. A time plus a duration
     is a time. A response or a request carries integers or text, so a time or duration is converted
     explicitly where it meets JSON, with a conversion that names the wire's form (option 2). Every amount
     of time in a specification is then a duration, and the unit is written wherever the service's
     representation is. Times written as text (ISO 8601) become one more form of conversion.
2. **How a time or a duration is converted to the form the service uses.** What the form must do:
   - **work in both directions.** `sessions` needs only the direction to the wire: a lifetime in a request
     body and an expiry in an expected response. A later service will return a time that the
     specification binds with `any` and then compares with `now`, which is the direction from the wire.
     The form chosen now must be able to do that later without a second mechanism;
   - **not read backwards.** In many languages `seconds(5)` makes a duration of five seconds (C++'s
     `std::chrono::seconds`, Java's `Duration.ofSeconds`, Kotlin's `5.seconds`). The conversion here goes the
     other way, from a duration to a number of seconds;
   - **grow** to the forms services use: seconds, milliseconds, Unix seconds and milliseconds, ISO 8601 text,
     and the date format of HTTP headers;
   - **fit the language**: words rather than symbols (ADR 0015), no implicit conversions, and `in` already
     means membership.

   The options:
   - (a) **`<expression> as <form>`**, with the form in words: `ttl as seconds`,
     `(now + ttl) as unix seconds`, and later `t as iso 8601`. The same form works in a pattern for the
     direction from the wire: `{"expires_at": any expires as unix seconds}` binds `expires` as a time.
     The form names the service's representation, so it does not read as making a duration. The cost is
     one keyword, `as`, and a precedence rule (below). The words of a form are keywords only after `as`, so
     a state may still be called `seconds`.
   - (b) **Functions**, like `count(…)`: `seconds(ttl)`, `unix_seconds(now + ttl)`, `iso8601(t)`. No new
     keyword or precedence, but `seconds(ttl)` reads as making a duration, and a function has no natural
     reverse in a pattern: bindings would need something else, such as comparing the bound integer with
     `unix_seconds(now)`, which keeps the binding an integer.
   - (c) **`ttl in seconds`.** The most natural English, but `x in s` already tests membership, and
     `ttl in seconds` would parse as one or the other depending on whether a state is called `seconds`.
   - (d) **Declared once per specification**, such as "times are Unix seconds", with JSON converting
     implicitly. Least noise, but the conversion is invisible where it happens, a service that writes
     times in two forms needs overrides per field anyway, and it breaks ADR 0015's rule that values are
     never converted implicitly. It could come later as a shorthand over (a).

   **How tightly `as` binds.** Rust, Kotlin, TypeScript and C# bind `as` more tightly than `+`, so a reader
   who knows them reads `now + ttl as unix seconds` as `now + (ttl as unix seconds)`. SQL's `CAST(… AS …)`
   brackets its operand. `as` therefore binds more tightly than arithmetic, and a sum needs parentheses:
   `(now + ttl) as unix seconds`. A reader who expects the other reading is protected by the types:
   `now + (ttl as unix seconds)` adds an integer to a time, and `ttl as unix seconds` converts a duration as
   if it were a time. Both are errors before anything runs, and the message suggests the parentheses.
3. **Drawing durations.**
   - (a) **`duration between <a> and <b>`**, both included, like `integer between`. It draws whole
     multiples of the smallest unit written in its bounds: `duration between 1s and 24h` draws whole
     seconds. It shrinks towards the bound closest to zero, and favours boundary values as ADR 0018 does for
     integers.
   - (b) Integers turned into durations by a function. Two steps for what one expression says.
4. **How time passes.**
   - (a) A declaration, `time passes by <random>`, whose definition draws durations. The framework then
     performs a step "time passes" between actions, as often as it chooses an action, and generates and
     shrinks it like an action. It keeps `now` out of the author's hands, but it is a construct of its own,
     and the runtime, the report and the corpus comparison of shrunk cases each gain a kind of step that is
     not an action.
   - (b) **An action without a request that the author writes:**
     `action timestep(delay from delays) { afterwards now becomes now + delay }`. It uses only what the
     language already has: an action, an argument drawn from a `random` definition, and
     `afterwards … becomes`. The runtime chooses, draws, shrinks and reports it like any action, and
     invariants are checked after it as after any action (ADR 0019), so nothing below the language changes.
     Other changes to the environment, such as injected faults, are likely to take the same shape, so the
     language grows by states that the environment has, not by a construct for each.

     It makes `now` a state the specification sets, which allows moving it backwards. That is not a
     problem to guard against. Wall clocks do move backwards (an NTP correction steps them), the guest can
     set `CLOCK_REALTIME` backwards, and a service that misbehaves when they do is worth specifying. A
     specification that moves the clock backwards by mistake predicts responses the service does not give,
     which fails as visibly as any other mistake in the model.

     What it costs is two rules. An action without a request has no `expect`, and may change only the
     environment, which is `now` for now: one that changed the model alone would make the model disagree
     with the service without anything to show for it. And `now` stays built in rather than declared with
     `state`, because a time has no literal to start it with.
   - (c) Time passes by a random duration before every action, without anything in the specification.
     Every specification would pay for it, and every report would show times that do not matter to most
     failures.
   - (d) A wait inside an action (`then wait 5s`). It ties the passing of time to particular actions, so a
     bug that needs time to pass between two other actions is found only if the author thought of it.

   A language that grows a construct for every feature is harder to review. All else being equal, a
   mechanism that existing syntax already expresses is preferred to a new one.
5. **The instant a test case starts at.**
   - (a) **Fixed by the framework: 2030-01-01 00:00:00 UTC, and reported with the seed.** Every test case
     and every replay starts at the same instant, so a failure reproduces from its seed alone. A
     specification never depends on the value, because `now` stands for it.
   - (b) Set by the specification. Useful for a service whose behaviour depends on the date, which no corpus
     entry has yet.
   - (c) Drawn by the framework, like an argument. It would find date bugs (leap days, 2038), at the cost of
     larger failures, before any specification needs it.
   - (d) The host's time at the start of the run. Different in every run, so a seed no longer reproduces a
     failure.
6. **When the guest's clock is set.**
   - (a) **Before every request**, to the model's `now`. Time stands still between steps except when an
     action moves `now`. `now` is always a whole second, so the milliseconds that pass while one
     request is handled do not reach the next second, and a service that reads the time in whole seconds
     sees exactly the model's `now`.
   - (b) Only when time passes, and at the start of a test case. Fewer messages to the agent, but real time
     runs between them, and a long test case against a slow service could cross into the next second.
7. **Without isolation** (`pbt run --no-isolation`, ADR 0014), the framework cannot set the service's clock.
   - (a) **A specification that uses `now` is refused**, with exit code 2 and a message
     that says why.
   - (b) Run it, with time passing by sleeping. Waits of a day would take a day, and `now` would still be
     wrong by the time the request arrives.
   - (c) Run it, and let checks that use `now` fail. A run that says "violation" when it means "cannot
     test this here" is worse than one that refuses.

## Decision

1c, 2a (with `as` binding more tightly than arithmetic), 3a, 4b, 5a, 6a, 7a, if accepted.

### `sessions` in the proposed syntax

```text
// Session tokens that expire, over HTTP with JSON bodies.
service sessions {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}

// The expiry and the lifetime of every session that has not been deleted, and every token the
// service has returned.
state expiry = empty map
state lifetime = empty map
state issued = empty set

random ttls = duration between 1s and 24h
// Lifetimes the service must refuse, as they are sent: whole seconds.
random invalid_ttls = integer between -1000 and 0 or integer between 86401 and 100000
random delays = earlier ttls or duration between 1s and 28h
random tokens = one of issued or text matching /[A-Za-z0-9_-]{22}/

// Time passes between requests.
action timestep(delay from delays) {
  afterwards now becomes now + delay
}

// No session lasts longer than its lifetime from now.
invariant within_lifetime {
  expiry[token] <= now + lifetime[token] for each token in expiry
}

action create(ttl from ttls) {
  request http POST "/sessions" on api with body {"ttl": ttl as seconds}
  expect status 201, body {"token": any token, "expires_at": (now + ttl) as unix seconds}
    where token not in issued
  afterwards expiry[token] becomes now + ttl
  afterwards lifetime[token] becomes ttl
  afterwards token in issued
}

action create_invalid(ttl from invalid_ttls) {
  request http POST "/sessions" on api with body {"ttl": ttl}
  expect status 400, body {"error": "invalid_ttl"}
}

// A session expires at its expiry time, not after it.
action get(token from tokens) {
  request http GET "/sessions/{token}" on api
  when token not in expiry  -> expect status 404, body {"error": "not_found"}
  when now >= expiry[token] -> expect status 401, body {"error": "expired"}
  otherwise                 -> expect status 200, body {"expires_at": expiry[token] as unix seconds}
}

action refresh(token from tokens) {
  request http POST "/sessions/{token}/refresh" on api
  when token not in expiry  -> expect status 404, body {"error": "not_found"}
  when now >= expiry[token] -> expect status 401, body {"error": "expired"}
  otherwise                 -> {
    expect status 200, body {"expires_at": (now + lifetime[token]) as unix seconds}
    afterwards expiry[token] becomes now + lifetime[token]
  }
}

action delete(token from tokens) {
  request http DELETE "/sessions/{token}" on api
  when token not in expiry -> expect status 404, body {"error": "not_found"}
  otherwise                -> {
    expect status 204
    afterwards token not in expiry
    afterwards token not in lifetime
  }
}
```

`timestep` is an action like the others, and sends no request. `delays` draws from `earlier ttls` first, so
time often passes by exactly a session's lifetime, which is
the boundary `inclusive-expiry` and `expired-refresh` sit on. That works because lifetimes and delays are
both durations. Boundary values make a lifetime and a delay of `1s` likely as well.

The invariant does not test the service; it catches a mistake in the specification (ADR 0019), such as a
`refresh` that adds the lifetime to the old expiry. It reads `now`, so it can change truth when time passes.

The invalid lifetimes stay integers: they are values the service must refuse, written as they are sent,
and several of them (`0`, negative numbers) are not lifetimes at all.

### New elements

- **Durations** are a type. A duration is written as a whole number followed by a unit: `ms`, `s`, `m`, or
  the new `h`, as in `24h`. They are the same literals as in the `service` block (ADR 0013), which gains
  `h` as well.
- **Times** are a type: an instant, to the millisecond. A time has no literal in this version; `now` and
  arithmetic on it are the only ways to get one.
- **`now`** is a built-in state: the current time of the test case. Like every expression in an action, it
  means the time before the action. An action takes no time, so in `afterwards expiry[token] becomes
  now + ttl` it is the time the request was handled. `afterwards now becomes <time>` sets it, in any
  action; it must stay a whole number of seconds, and a value that is not is a mistake in the
  specification. `now` is a reserved name: a state, a `random` definition, an argument or a binding cannot
  be called `now`.
- **Actions without a request.** `request` may be left out of an action. Such an action sends nothing, has
  no `expect` and no rules, and its `afterwards` lines may only set `now`; `pbt check` rejects one that
  changes anything else. It is chosen, drawn, shrunk, reported (`timestep delay 1s`) and followed by the
  invariants like any other action.
- **Arithmetic and comparison.**

  | Expression | Result |
  |---|---|
  | time `+` duration, duration `+` time, time `-` duration | time |
  | time `-` time | duration |
  | duration `+` duration, duration `-` duration, `-` duration | duration |
  | `=`, `!=`, `<`, `<=`, `>`, `>=` between two times, or two durations | condition |

  Mixing a time or a duration with an integer is an error before anything runs, with a message that
  suggests `as`.
- **`as`** converts a time or a duration to the form a service uses. `<duration> as seconds` is an integer
  of seconds. `<time> as unix seconds` is an integer of seconds since the Unix epoch. A value that is not a
  whole number of seconds is a mistake in the specification, not rounded. `as` binds more tightly than
  every other operator, so `(now + ttl) as unix seconds` needs its parentheses. A time or a duration
  cannot be written in a JSON value, a path or interpolated text without `as`; doing so is an error before
  anything runs, and the message names the forms that fit. `as` and the form after it are keywords only
  together, so names such as `seconds` stay free.
- **`duration between <a> and <b>`** draws a duration from `a` to `b`, both included, in whole multiples of
  the smallest unit in `a` and `b`. It favours boundary values (the ends, the values next to them, and the
  value closest to zero), and shrinks towards the value closest to zero, as `integer between` does
  (ADR 0018). `earlier` and `or` work with durations as with any other value.
- **The start of a test case.** `now` is 2030-01-01 00:00:00 UTC. `pbt run` reports this instant with the
  seed.
- **The service's clock.** In a VM, the framework sets the guest's `CLOCK_REALTIME` to `now` before every
  action's request; invariants send none (ADR 0019). It does this for every specification, with or
  without `now`, so that every test case starts at the same instant. With `--no-isolation`, a
  specification that uses `now` is refused with exit code 2: "`sessions.pbt` uses time
  (`now`), which needs the service's clock; run it without `--no-isolation`". `pbt check` and `pbt fmt`
  work as before.

### Out of scope

- `CLOCK_MONOTONIC`, which the guest cannot move backwards or freeze. A service that measures time with it
  sees only the real milliseconds that pass, so its time-dependent behaviour cannot be tested.
- Forms other than `seconds` and `unix seconds`: milliseconds, ISO 8601 text, the date format of HTTP
  headers, and time zones. Each is one more form after `as`.
- `as` in a pattern, which converts from the wire: `any expires as unix seconds`. The form above is chosen
  so that it can work this way, but it is built when a corpus entry needs it.
- Time literals (a fixed date), multiplying a duration by an integer, and units longer than an hour.
- Time passing by less than a second.
- Time that passes during an action, such as a request that is expected to time out.
- Behaviour that happens without a request, such as a job that deletes expired sessions in the background.
  Its effects show at the next request, but a specification cannot yet say when such a job may run.
- A start instant chosen by the specification, or drawn by the framework.

## Consequences

- `sessions` can be specified, and all four of its planted bugs can be caught, but only in a VM. Its
  acceptance test runs with `devbox run test-vm` on macOS. It cannot run with plain processes in
  `devbox run test-pbt`, which is where Linux CI would run it until the Firecracker driver exists.
- The VM layer does something visible that `--no-isolation` cannot. This is the first feature of the
  specification language that needs it.
- There is one concept of an amount of time: the duration, in the `service` block and in the model,
  including the passing of time. Where a service represents time, the specification names the representation.
- The language gains its first types beyond integers, text, conditions, maps and sets, still inferred and
  never annotated, and its first conversion, `as`. Later forms (ISO 8601, milliseconds) and the direction
  from the wire extend `as` rather than adding constructs.
- Time passing is an ordinary action, so the runtime, the report and the corpus comparison of shrunk cases
  (ADR 0006) do not change. In `expected.json`, the step is `{"op": "timestep", "seconds": n}`, and shape
  comparison counts durations by their magnitude, as it does integers.
- `now` is the first state the environment has rather than the model. Injected faults are expected to add
  more, set by actions without a request in the same way.
- Every request costs one more message to the guest agent, to set the clock. It is a local vsock round
  trip, small next to the restore that every test case already pays for.
- Because every test case starts at the same instant, a service that uses the time to make ids or tokens
  behaves the same in every test case. This helps replay.

Work, once accepted:

1. `pbt-dsl`: the `h` unit; durations and times as types, with their arithmetic, comparisons and
   conversion with `as`; `now`; `duration between`; actions without a request. In the lexer, parser,
   checker (types, the reserved name, what an action without a request may change), formatter and
   interpreter.
2. `pbt-runner`, `pbt-vm` and `crates/pbt/src/setup.rs`: set the guest clock before every request; refuse
   time with `--no-isolation`.
3. `crates/pbt/src/report.rs`: report the start instant.
4. `corpus/sessions/sessions.pbt`, `crates/pbt-corpus/tests/sessions_vm.rs`, and the `test-vm` script.
5. `docs/language.md`.

New open questions if accepted: forms other than seconds (text, milliseconds, time zones); `as` in
patterns, from the wire; the start instant chosen by the specification or drawn by the framework; time
passing during a request (timeouts); behaviour in the background, without a request.
