# The specification language

This is the reference for `.pbt` specifications as they are today. The reasons behind each choice are in the
ADRs: [0011](adr/0011-form-of-the-dsl-and-its-model-language.md) (why a language of its own),
[0012](adr/0012-syntax-of-the-dsl-version-1.md) (version 1), [0013](adr/0013-run-configuration.md) (the
`service` block), [0015](adr/0015-syntax-of-the-dsl-version-2.md) (version 2),
[0019](adr/0019-check-invariants-after-every-action.md) (invariants) and
[0020](adr/0020-time-in-the-dsl.md) (time). The examples come from the corpus:
[`kv-store.pbt`](../corpus/kv-store/kv-store.pbt), [`accounts.pbt`](../corpus/accounts/accounts.pbt) and
[`sessions.pbt`](../corpus/sessions/sessions.pbt).

A specification says what a service must do, as a reviewer would want to read it. Every line is a
statement about the service; `=` always means "is equal to", and nothing is assigned.

## Structure

A file has one `service` block, and any number of `state`, `random`, `action` and `invariant` declarations,
in any order. Comments start with `//` and stand on a line of their own.

```text
service accounts { … }

state balances = empty map
state issued = empty set

random ids = one of issued or integer between 1 and 1000

action open() { … }
invariant no_negative_balance { … }
```

`pbt check` reports mistakes with their place in the file before anything runs. `pbt fmt` writes the one
canonical layout.

## The service

```text
service kv_store {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}
```

| Entry | Meaning | Default |
|---|---|---|
| `image = "<ref>"` | the OCI image, by digest or by tag; a tag is resolved to a digest once per run | required |
| `layer "<dir>" at "<path>"` | a directory, relative to the specification, added to the image; repeatable | none |
| `workdir = "<path>"` | the working directory | the image's |
| `command = ["…", …]` | the full command, replacing the image's | the image's |
| `env NAME = "…"` | an environment variable; repeatable | the image's |
| `port <name> = <number>` | the number the service listens on for a port name; one port for now | required |
| `ready_timeout = <duration>` | how long to wait for every port to accept a connection (`500ms`, `10s`, `2m`, `1h`) | `30s` |

Strings in `command` and `env` may name a port, as in `"{api}"`, which stands for its number. With
`pbt run --no-isolation`, the command runs on the host; a `workdir` inside a layer's path is that layer's
directory there.

## State

```text
state store = empty map
state issued = empty set
```

The model's state at the start of every test case. A map holds values by key; a set holds elements.
Their types follow from how they are used.

## Random values

`random <name> = <alternative> or <alternative> …` defines values that action arguments are drawn from.
The first alternative is the simplest, and shrinking moves towards it.

| Alternative | Draws |
|---|---|
| `text` | any text, shrinking towards the empty string |
| `text matching /<regex>/` | text that matches the regular expression, shrinking towards the shortest match |
| `integer between <a> and <b>` | an integer from `a` to `b`, both included, often a boundary value (the ends, the values next to them, and the value closest to 0); shrinking towards the value closest to 0 |
| `duration between <a> and <b>` | a duration from `a` to `b`, such as `duration between 1s and 24h`, in whole steps of the smallest unit in `a` and `b` (here seconds); boundary values and shrinking as for integers |
| `earlier <random>` | a value drawn from that definition earlier in the same test case |
| `one of <state>` | an element of a set, or a key of a map, from the model's state; the smallest is the simplest |

```text
random keys = earlier keys or text matching /[A-Za-z0-9_-]{1,64}/
random amounts = earlier amounts or integer between 1 and 2000
random ids = one of issued or integer between 1 and 1000
```

`earlier` and `one of` have nothing to draw at first. While they cannot, the other alternatives are used.
An action with an argument that cannot be drawn yet is not chosen, so `random existing = one of balances`
makes an action that only ever acts on accounts that exist. A definition that can never draw anything is
an error.

## Actions

An action is one thing that can be done to the service, told in full: the request, what the response must
be, and how the state changes.

```text
action withdraw(id from ids, amount from amounts) {
  request http POST "/accounts/{id}/withdraw" on api with body {"amount": amount}
  when id not in balances    -> expect status 404, body {"error": "not_found"}
  when amount > balances[id] -> expect status 409, body {"error": "insufficient_funds"}
  otherwise                  -> {
    expect status 200, body {"balance": balances[id] - amount}
    afterwards balances[id] becomes balances[id] - amount
  }
}
```

- **Arguments** are `<name> from <random>`.
- **`request`**: `request http <METHOD> "<path>" on <port> [with body <value>]`. `{…}` in the path inserts a
  value, URL-encoded. A body is text, or JSON (below), which is sent as `application/json`. Requests are
  built from the arguments only.
- **Expectations**: one `expect` line, or rules. Each `when <condition>` is tried in order against the state
  before the action, and `otherwise` is the last rule; exactly one applies. After a rule's `->` comes one
  `expect` line, or a block `{ … }` with the `expect` line and `afterwards` lines that apply only when that
  rule matched.
- **`afterwards`** lines outside the rules apply whatever rule matched.

The framework chooses which actions to perform, with which arguments, and how many per test case. An
action that only reads, such as kv-store's `size`, has no `afterwards` lines:

```text
action size() {
  request http GET "/size" on api
  expect status 200, body "{count(store)}"
}
```

An action without a `request` changes the environment rather than the service. It has no expectations,
and its `afterwards` lines may only set `now` (see [Time](#time)); a change to the model needs a request
whose response shows it.

## Expectations

`expect <field> <value>, …` checks the response's fields; a field that is left out is not checked. For
`http` the fields are `status` (an integer) and `body` (text, or a JSON pattern). `headers` cannot be
checked yet.

```text
expect status 200, body store[key]
expect status 204
```

### JSON bodies

A body in braces or brackets is JSON, written as JSON, with any expression in place of a value.

```text
expect status 200, body {"id": id, "balance": balances[id]}
```

- An object matches an object with **exactly** these fields. End it with `...` to allow other fields too:
  `{"id": id, ...}`.
- An array matches an array of the same length, element by element.
- An integer matches only a JSON number with that value, and text only a JSON string: `1000` does not
  match `"1,000"` or `"1000"`.
- A string's `{…}` interpolates; write `\{` for a literal brace in a string.

### Values from the response

`any <name>` in a pattern matches any value there and gives it a name. `where <condition>` after the
`expect` line adds a condition the response must meet.

```text
action open() {
  request http POST "/accounts" on api
  expect status 201, body {"id": any id, "balance": 0} where id > 0 and id not in issued
  afterwards balances[id] becomes 0
  afterwards id in issued
}
```

A bound name can be used in `where` and in the rule's `afterwards` lines. A name bound but never used is
an error: write the value it must have instead.

## After an action

An `afterwards` line states what is true of the state after the action. Every expression, on either side,
means the state **before** the action; only what the line describes is the state after.

| Line | Meaning |
|---|---|
| `afterwards x becomes e` | `x` has the value `e` had before the action |
| `afterwards x[k] becomes e` | the entry `k` of the map `x` has that value |
| `afterwards k not in x` | `k` is not a key of the map `x`, or not an element of the set `x` |
| `afterwards k in s` | `k` is an element of the set `s` |

Everything the lines do not mention keeps its value. Lines that contradict each other are an error. When
they contradict each other only in some test cases, such as a transfer whose two accounts are the same, the
run reports a mistake in the specification with the smallest such case, and `pbt run` exits with 2.

```text
action transfer(source from ids, target from ids, amount from amounts) {
  request http POST "/transfers" on api with body {"from": source, "to": target, "amount": amount}
  when source not in balances    -> expect status 404, body {"error": "not_found"}
  when target not in balances    -> expect status 404, body {"error": "not_found"}
  when amount > balances[source] -> expect status 409, body {"error": "insufficient_funds"}
  // A transfer to the same account changes nothing.
  when source = target           -> {
    expect status 200, body {"from_balance": balances[source], "to_balance": balances[source]}
  }
  otherwise                      -> {
    expect status 200, body {
      "from_balance": balances[source] - amount,
      "to_balance": balances[target] + amount,
    }
    afterwards balances[source] becomes balances[source] - amount
    afterwards balances[target] becomes balances[target] + amount
  }
}
```

## Invariants

An invariant is a list of conditions on the model, one per line, that hold before the first action and after
every action. They are checked when the specification is loaded, against the starting state, and after each
action whose response met its expectations. The framework never chooses an invariant.

```text
invariant no_negative_balance {
  balances[id] >= 0 for each id in balances
}

invariant balances_add_up {
  sum of balances[id] for each id in balances = net
}
```

A failure is reported as an `invariant` violation, with the invariant, the action it followed and the
states it read. An invariant cannot send a request: anything that observes the service is an action, so
that the framework chooses when it happens, and the service still sees actions back to back.

Model invariants check the specification itself: `balances_add_up` catches a `transfer` that forgets to
change `source`, at the transfer. When the model holds only values the specification computed, as here, a
failure means the specification is wrong. When it holds values the service returned, it can also mean the
service is.

## Time

A specification that uses `now` tests how the service behaves as time passes. The framework controls the
service's clock, so this needs isolation: `pbt run --no-isolation` refuses such a specification.

```text
random ttls = duration between 1s and 24h
random delays = duration between 1s and 28h or earlier ttls

// Time passes between requests.
action timestep(delay from delays) {
  afterwards now becomes now + delay
}

action create(ttl from ttls) {
  request http POST "/sessions" on api with body {"ttl": ttl as seconds}
  expect status 201, body {"token": any token, "expires_at": (now + ttl) as unix seconds}
    where token not in issued
  afterwards expiry[token] becomes now + ttl
  afterwards lifetime[token] becomes ttl
  afterwards token in issued
}
```

- **Durations** are amounts of time: a whole number and a unit, `ms`, `s`, `m` or `h`, such as `10s`.
- **Times** are instants. `now` is the current time of the test case; there are no time literals.
- **`now`** is a built-in state. Every test case starts at 2030-01-01 00:00:00 UTC, which `pbt run`
  reports. Time stands still unless an action sets `now`, as `timestep` above does. `now` is always a
  whole number of seconds; setting it to anything else is a mistake in the specification. It can also
  move backwards, as a wall clock does when it is corrected.
- **The service's clock** is set to `now` before every request.
- **`as`** writes a time or a duration in the form the service uses: `<duration> as seconds` and
  `<time> as unix seconds` are integers. A time or a duration in a JSON value, a path or interpolated text
  needs `as`. `as` binds more tightly than any operator, so a sum needs parentheses:
  `(now + ttl) as unix seconds`. A value that is not a whole number of seconds is a mistake in the
  specification.

## Expressions

| Kind | Forms |
|---|---|
| Values | text `"…"` with `{…}` interpolation; integers such as `-5`; durations such as `10s`; `true`, `false`; `empty map`, `empty set` |
| Names | arguments, bound values, states, and `now` |
| Arithmetic | `a + b`, `a - b`, `-a`, on integers or durations; a time plus or minus a duration is a time, and a time minus a time is a duration; leaving the 64-bit range is a mistake in the specification |
| Comparison | `=`, `!=`, and on integers, durations or times `<`, `<=`, `>`, `>=`; comparisons do not chain |
| Conversion | `d as seconds`, `t as unix seconds` (see [Time](#time)) |
| Collections | `x[k]` (a map's entry), `k in x`, `k not in x`, `count(x)` |
| Logic | `and`, `or`, `not` |
| Every element | `<condition> for each k in x`: the condition holds for every key of the map `x`, or element of the set `x` |
| Sum | `sum of <integer> for each k in x`: the integers added up, one for each key or element |

`for each` binds most loosely: `a and b for each k in x` states both conditions for every `k`; use
parentheses for a narrower scope. After `in` comes a name, possibly indexed, so in
`sum of m[k] for each k in m = n` the sum is compared with `n`. The name `k` can be used only in that
expression, and must not already be defined.

There are no type annotations: text, integers, durations, times, conditions, maps and sets are inferred,
and mixing them is an error before anything runs. Values are never converted, except that interpolation
writes an integer in decimal, and `as` writes a time or a duration as an integer. Looking up a map entry that does not exist is a mistake in the specification.

## Layout

`pbt fmt` writes two-space indentation, one rule per line with the `->` of a run of rules aligned, a blank
line between declarations (consecutive `state` and `random` lines stay together unless separated by a blank
line), and the `service` entries in a fixed order. A line longer than 100 characters breaks: first `where`
moves to a line of its own, then a body's JSON object puts one field on each line.
