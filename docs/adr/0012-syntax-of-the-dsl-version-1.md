# 0012. Syntax of the DSL, version 1

- **Status:** Accepted; option 8 revised by [0013](0013-run-configuration.md) (the service's setup is in the specification);
  extended by [0015](0015-syntax-of-the-dsl-version-2.md) (`afterwards` lines give values with `becomes` instead of `=`);
  invariants replaced by [0019](0019-check-invariants-after-every-action.md) (conditions on the model, checked after every action);
  interactions that are not a reply are expected with `expect` lines of their own, by [0021](0021-effects-in-the-dsl.md);
  the request line starts with `do` instead of `request`, by [0039](0039-mark-an-action-s-stimulus-with-do.md);
  operations on values are calls, as `count(…)` is, the request line is `do … to <service>.<port>` and the response line `expect response with …`, by [0040](0040-make-the-dsl-s-syntax-consistent.md);
  a `service` block names its platform, and `port` lines are written inside `platform server`, by [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md);
  `=` gives a value and `==` compares, reversing decision 9, by [0054](0054-name-expressions-with-let.md)
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0011](0011-form-of-the-dsl-and-its-model-language.md), [open questions: DSL](../open-questions.md#dsl)

## Context

ADR 0011 decided that specifications are written in an external language of the project's own, optimised
for a human reviewer reading what a coding agent wrote. This record fixes the concrete syntax of version 1.

Version 1 must express exactly what `corpus/kv-store` needs (see ADR 0011 for the list), and must leave room
for what comes later: environment actions, time, effects, mocks, other protocols, and a rich language for
generating data.

The test of the syntax is the reviewer's question: *what is this service supposed to do?* A specification
should answer it directly, without the reader having to understand how the framework tests it.

## Options considered

The choices, each tried against `kv-store`:

1. **Block structure:** braces, or significant indentation. Agents and diffs handle braces more reliably,
   and a canonical formatter removes their visual cost.
2. **Where the model's behaviour lives:** in a self-contained model (state plus operations with outcomes),
   with actions only binding operations to requests; or in self-contained actions, each telling the
   whole story of one operation. A separate model splits each operation's meaning across two places,
   joined by outcome names.
3. **Conditional behaviour:** `if`/`else` inside expressions, or one rule per case
   (`when … -> …` / `otherwise -> …`). One rule per case puts each situation on a line of its own.
4. **Expected responses:** protocol-specific statements (`status 200`), or protocol-neutral patterns over
   a response whose fields the protocol defines. Protocol-specific statements read well for HTTP, but every
   new protocol would add keywords to the core language. Patterns can be written as a record in braces
   (`expect { status: 200, body: "" }`) or as a list of fields (`expect status 200, body ""`). Braces read
   like a JSON object, and structured values such as JSON bodies, gRPC messages and GraphQL data will need
   a pattern syntax of their own, for which braces are the natural choice.
5. **Data generation:** derived from declared types, or written as named definitions of random values that
   arguments draw from. Types would hide generation behaviour (such as reusing earlier keys) behind type
   declarations, and would start a type language that the project does not want. Named definitions make
   generation explicit, and are where a richer generation language can grow.

   Their keyword was the hardest choice. Testing libraries use jargon: `generator` (QuickCheck and most of
   its descendants), `strategy` (Hypothesis, proptest) and `arbitrary` (fast-check, jqwik, FsCheck); to most
   developers a generator is a function that yields values. Plain nouns either suggest something else
   (`pool`: thread pools; `dataset`: a fixed list; `series`, `sequence`: an order, and SmallCheck's
   exhaustive enumeration; `set`: a verb and a data type) or take names authors want (`values`, `items`).
   `define` and `let` say that something is defined but not what. A bare `keys = …` without a keyword loses
   the label that tells a reader what the line is. `random` reads naturally (`random keys = …`) and says
   what the reader needs to know: the test draws these values, rather than using fixed ones. It can suggest
   that tests are not reproducible, which they are: every test case can be replayed exactly from its seed
   (ADR 0008).
6. **Protocol and ports:** a protocol on the service, or named ports on the service and a protocol on each
   request. A service can expose several ports with different protocols.
7. **The keyword for an operation:** `command`, the usual term in stateful property-based testing
   (Erlang QuickCheck, Hedgehog), or `action`. To most developers `command` suggests a CLI or the command
   pattern, and the reviewer is not assumed to know the testing literature. `action` reads as "something
   that can be done to the service", and is also the term TLA+ uses for specifications.
8. **How to run the service** (image, start command, port numbers): inside the specification, or outside
   it. It is deployment configuration, not behaviour.
9. **What `=` means:** assignment in some places (state changes) and definition or comparison in others,
   or equality everywhere. With assignment, `afterwards store[key] = value` is an instruction to the
   framework. With equality, it is a statement about the service's state after the action, which matches
   the language's aim of stating what is true rather than how to test it. Declarative specification
   languages (TLA+, Z, Alloy) take the second view, and add a frame rule so that a statement about one
   part of the state does not leave the rest undetermined.

## Decision

Version 1 uses braces (1), **self-contained actions** (2), one rule per case (3), **protocol-neutral
patterns** written as a list of fields (4), **`random`** definitions and no type language (5), named ports
with the protocol on each request (6), **`action`** as the keyword (7), keeps run configuration out of the
specification (8), and has **no assignment: `=` always means "is equal to"** (9).

### `kv-store` in version 1

```text
// An in-memory key-value store over HTTP.
service kv_store {
  port api
}

state store = empty map

random keys = earlier keys or text matching /[A-Za-z0-9_-]{1,64}/
random values = text

action put(key from keys, value from values) {
  request http PUT "/kv/{key}" on api with body value
  when key in store -> expect status 200, body ""
  otherwise         -> expect status 201, body ""
  afterwards store[key] = value
}

action get(key from keys) {
  request http GET "/kv/{key}" on api
  when key in store -> expect status 200, body store[key]
  otherwise         -> expect status 404
}

action delete(key from keys) {
  request http DELETE "/kv/{key}" on api
  when key in store -> expect status 204, body ""
  otherwise         -> expect status 404
  afterwards key not in store
}

invariant size {
  request http GET "/size" on api
  expect status 200, body "{count(store)}"
}
```

### Elements

- **`service <name> { port <name> … }`** names the service and the ports it exposes. A port name is how
  actions refer to a way into the service. It says nothing about the port's number or how the service is
  started; see "Ports and run configuration" below.
- **`state <name> = <initial value>`** declares the model's state and states its value at the start of every
  test case. It is plain data: a specification may declare several `state` lines. The model's behaviour
  lives entirely in the actions.
- **`random <name> = <values>`** defines a range of values that arguments are drawn from: the name is equal
  to the right-hand side by definition. Version 1 has:
  - `text`: any text;
  - `text matching /<regex>/`: text matching a regular expression;
  - `earlier <name>`: a value already drawn from that `random` definition earlier in the same test case;
  - `<a> or <b>`: either alternative. When an alternative cannot produce a value (no earlier value yet),
    the other is used.

  Simpler values are tried first, which is the rule from ADR 0008: the first alternative of `or` is the
  simpler one, `text` shrinks towards the empty string, and `text matching` shrinks towards the shortest
  match. A richer generation language (fixed lists of values, boundary values, weights, invalid inputs,
  structured data)
  grows from here in later versions.
- **`action <name>(<argument> from <name>, …) { … }`** is the complete story of one operation:
  - one **`request`** line: `request <protocol> <request> on <port>`. For `http`, the request is a method,
    a path (a string with `{…}` interpolation, URL-encoded automatically) and an optional
    `with body <expression>`;
  - the expectation: a single **`expect`** line, or **`when <condition> -> expect …`** rules followed by one
    **`otherwise -> expect …`**. Rules are tried in order against the state *before* the action, and
    exactly one applies;
  - zero or more **`afterwards`** lines, which state what is true of the model's state after the action.
    They are the only way state changes; see "State after an action" below.
- **`expect <field> <expression>, …`** is a partial pattern over the response: `expect status 200, body ""`
  reads as "expect status 200 and an empty body". A field that is left out is not checked.
  - The fields, and their types, are defined by the protocol of the action's `request` line. For `http`
    they are `status` (a number), `headers` and `body` (text). The core language knows nothing about any
    protocol's fields.
  - The checker rejects a field the protocol does not define (`expect stauts 200`) and a value of the
    wrong type (`expect status "200"`) when the specification is loaded, before anything runs. A field
    that was not recognised can never silently drop a check.
  - Braces are not used for expectations. They are reserved for patterns over structured values in later
    versions, such as a JSON body: `expect status 200, body {"count": 3}`.
- **`invariant <name> { … }`** is an action without arguments that observes the service without changing it.
  A failure is reported as an `invariant` violation (ADR 0004), not a `response` violation. In version 1 an
  invariant is performed like any other action, so it can appear anywhere in a test case.
- **Expressions** are small and side-effect free: literals, names of state and arguments, `in` / `not in`,
  `=` / `!=`, `and` / `or` / `not`, indexing (`store[key]`), `count(…)` and string interpolation `"{…}"`.
  There are no type annotations. The checker infers types, and reports mistakes such as `count` of a
  string before anything runs.
- **Comments** start with `//`.
- **File extension:** `.pbt`. The `kv-store` specification is `corpus/kv-store/kv-store.pbt`.

The framework picks among actions and invariants, and decides how long a test case is.

### State after an action

The language has no assignment. Every `=` states that two things are equal: initially (`state`), by
definition (`random`), in a condition (`when count(store) = 0`), or after an action (`afterwards`).

An `afterwards` line is a **postcondition**, read as "after the action, this is true":

- `afterwards store[key] = value`: after the action, `store[key]` equals `value`;
- `afterwards key not in store`: after the action, `key` is not in `store`.

Two rules make the postconditions determine the next state exactly:

- **The frame rule.** Everything the action's `afterwards` lines do not mention stays as it was. After
  `put`, every key other than `key` keeps its value.
- **Only statements that determine one state are allowed.** In version 1 those are `x = e`, `x[k] = e`
  and `k not in x`, where `x` is a `state` name. A statement that many states would satisfy, such as
  `afterwards count(store) = 3`, is rejected when the specification is loaded, because it does not say
  which state the service should be in. Two lines that contradict each other are rejected as well.

The framework computes the next model state as the smallest change to the state that makes every
postcondition true. No solver is involved. The checker matches each `afterwards` line against a fixed set of
forms when the specification is loaded, and each form translates directly into one update:

| Postcondition | What the frame rule leaves free | Update |
|---|---|---|
| `x = e` | all of `x` | replace `x` with the value of `e` |
| `x[k] = e` | the entry `k` of `x` | insert or overwrite entry `k` |
| `k not in x` | the entry `k` of `x` | delete entry `k`, if present |

For example, `key not in store` alone is true of many states, such as an empty store. With the frame rule,
every entry other than `key` must keep its value, so the only state that fits is the old store without
`key`, and the update is a delete.

A line that matches none of the forms is rejected with an explanation. `afterwards key in store` does not
say which value `key` should have, so the checker suggests `store[key] = …` instead. A form is added to
the table only when it determines exactly one update. Underneath, that update is the same one an
assignment would make. The difference is in how the specification reads and what it may say.

Names on the right-hand side of an `afterwards` line, and in `when` conditions and `expect` lines, refer
to the state **before** the action. kv-store never needs anything else, because its right-hand sides are
arguments. A state that is updated from its own earlier value, such as a counter, raises the question of how
the before and after states are told apart when both appear in one line. That is left open (see
Consequences).

### Ports and run configuration

The specification names ports. Connecting a name to a real port is the job of the run configuration, which
is outside the specification (8). Two principles hold for every run configuration, now and later:

- **The service decides its ports.** The framework does not choose port numbers or require the service to
  accept one. The run configuration tells the framework which port number the service listens on for each
  port name. For a service packaged as an image, that is usually a fixed number such as `8080`.
- **The framework does not assume how the service is started.** The start command, its arguments and the
  environment come from the image's config by default (ADR 0010). The user can override them, but the
  framework never needs a particular argument or output from the service.

The format of the run configuration is a later decision. It will have to cover at least: the image, an
optional override of the start command and environment, the port number of each named port, and how to
tell that the service is ready (for example, when all its ports accept connections).

**Simplification in version 1.** The only service is the `kv-store` corpus entry, and its run
configuration stays as it is in `expected.json` (ADR 0006): the start command takes the port as an
argument, and the service announces it with `listening on <port>`. With a single declared port, that
announced port is `api`. This is a convenience of the corpus, not the general mechanism, and the
framework's code should keep the step that connects a port name to an address separate, so the general
mechanism can replace it.

### How other protocols fit

Version 1 has only `http`. This sketch shows how later protocols are meant to fit, and is illustration
only, not proposed syntax. Each protocol defines its request form and its response fields, and `expect`
works the same way for all of them:

| Protocol | Request | Response fields | Example |
|---|---|---|---|
| Text line protocol (Redis or memcached style) | `request line "GET {key}" on api` | `reply` | `expect reply "$-1"` |
| gRPC | `request grpc KvStore.Get {key: key} on api` | `code`, `message` | `expect code NOT_FOUND` |
| GraphQL | `request graphql "query { … }" on api` | `data`, `errors` | `expect data {"item": null}` |
| A command-line tool | `run "kv" "get" key` | `exit`, `stdout`, `stderr` | `expect exit 0, stdout value` |

Structured values appear in almost every protocol, which is why braces are kept for them.

Interactions that have no reply to an action are not expectations on a response: messages a service
publishes, webhooks it sends, and calls it makes to other services. They belong to the effects and mocks
constructs that ADR 0011 lists as later features, and are not fitted into `expect`.

### Canonical layout

The formatter fixes the layout: two-space indentation, one rule per line, and the `->` of an action's
rules aligned. A specification in canonical layout is the only form the framework writes, and the form
agents are told to produce.

## Consequences

- This settles the "Concrete syntax" question for version 1. Later features add constructs, each decided
  with the corpus entry that needs it.
- Each operation is read in one place, from request to state change. A model shared between protocols
  would mean repeating logic in each protocol's actions. If that becomes a real need, shared logic can be
  added later as named, side-effect-free functions without changing this structure.
- Protocols are added by defining their request form and their response fields with their types, not by
  adding keywords to the core language. The checker uses those definitions to catch misnamed fields and
  wrongly typed values in every protocol.
- Braces stay free for structured values. A pattern language for JSON bodies and other structured data is
  a later decision, and the syntax above does not rule one out.
- The generation language starts with four constructs and will grow. Because arguments name the `random`
  definition they are drawn from, growing it never changes how actions read.
- Types are inferred and never written. The checker already knows each argument's domain from the `random`
  definition it is drawn from, which leaves room for exhaustiveness checking later: reporting when an
  action's `when` rules do not cover every value its `random` definitions can produce. In version 1 every
  rule set ends with `otherwise`, so it is exhaustive by construction.
- The grammar is deliberately narrow. Things the `kv-store` SPEC states that version 1 cannot express are
  left out rather than approximated: rejecting invalid keys (`400`), `405` on `/size`, `404` on other paths,
  and the blanket rule that no request returns `5xx`. They need generation of invalid inputs and
  service-wide rules, which are later features.
- Expectations are deliberately partial. `get` on a missing key checks only the status. The Rust stand-in
  also checked that the body was empty, which the kv-store SPEC does not promise.
- `earlier keys` replaces the stand-in's hand-written "reuse a known key" logic. The DSL version's results
  are compared with the stand-in's as version 1's definition of done (ADR 0011).
- Keeping run configuration out of the specification means users will need a place for it. For now that
  is `expected.json` for corpus entries. A run configuration format is a later decision, bound by the two
  principles above: the service decides its ports, and the framework does not assume how it is started.
- A service with more than one port cannot be run in version 1, because the corpus's announcement
  reports only one port.
- Without assignment, a reviewer can read every line of a specification as a statement about the service.
  The cost is that the framework, not the author, works out the next state, and the checker has to
  reject postconditions that do not determine one.
- Telling the before and after states apart in one line, as in a counter that goes up by one, needs a
  notation that version 1 does not have. TLA+ primes the after state (`counter' = counter + 1`). A more
  readable form for this language is decided with the first corpus entry that needs it.
- The README's vocabulary changes from "command" to "action" to match. Runtime code keeps its internal
  names (`StateMachine::Command`) for now.
