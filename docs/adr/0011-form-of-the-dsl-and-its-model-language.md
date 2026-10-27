# 0011. Form of the DSL and its model language

- **Status:** Accepted
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0010](0010-package-suts-as-oci-images.md), [open questions: DSL](../open-questions.md#dsl)

## Context

Specifications are currently written in Rust against the runtime's internal API
(`crates/pbt-corpus/src/kv_store.rs`). ADR 0004 allows this only until the DSL exists.

**Who the DSL is for.** The project's main purpose, by a wide margin, is an excellent experience for
developers who work with coding agents. In that workflow the agent writes most of the specification, and
the specification is the main thing a human reviews. A human needs to see from it what the service is
meant to do, without reading the service or the tests. So the DSL is optimised for **reading**: clarity
of intent and readability come first. Ease of writing by hand comes second, because an agent does most
of the writing.

Two decisions are tied together. The **form** is how a specification is written. The **model language**
is how the reference model's state and its updates are written. Both are expensive to change once
specifications exist, because every specification would have to be rewritten.

**Scope of version 1:** exactly what the `kv-store` corpus entry needs.

- the service: its OCI image (ADR 0010), its start command and its protocol (HTTP);
- a model whose state is a map from strings to strings;
- commands with generated arguments: a key that is either reused from the model or fresh, and a string
  value from an alphabet;
- for each command, the HTTP request built from its arguments, the response the model expects, and the
  model update;
- a check that is reported with its own kind (the size invariant).

**Out of scope for version 1, but the form must not rule these out:**

- commands that act on the environment rather than the SUT, such as advancing the clock or injecting a
  fault;
- time as part of the model, for example expiry;
- expected and forbidden file and network effects, and definitions of mocked external services;
- resource bounds and timeouts;
- protocols other than HTTP, GraphQL first;
- generators derived from OpenAPI or GraphQL schemas.

**Requirements that follow from that purpose:**

- A specification reads as a statement of intent: what the service must do, not how the test is run.
  Incidental machinery such as callbacks, maps of arguments and string escaping should not appear.
- The language is small and regular, so an agent can learn it from its documentation and produce it
  reliably, and a reviewer meets few surprises.
- Mistakes are caught before anything runs, with precise messages that both an agent and a human can act
  on.
- There is one canonical layout, so a reviewer sees only meaningful differences between versions.

**Requirements that follow from the runtime (ADR 0008):**

- A specification must be **deterministic**: the same choices must give the same commands, or replay and
  shrinking break.
- Generators must draw through the runtime's choice source and follow its rule that smaller choices give
  simpler values. A specification may not use its own randomness.
- The framework should be able to inspect a specification's structure (its commands, checks and effects),
  not only run it. This is needed for good error messages, for reports that use the specification's own
  names, and later for schema import.

## Options considered

Each option is shown with part of `kv-store`: the model, `put`, `get`, and the size check. The sketches
are illustrations for this decision only. None of them is accepted syntax.

### 1. A Rust embedded DSL (builders or macros); the model is Rust

```rust
spec! {
    service kv_store { image: "python:3.12-alpine@sha256:…", start: ["python3", "server.py", "--port", PORT] }
    model { store: BTreeMap<String, String> }
    command put(key: key(), value: string(VALUE)) {
        request: http::put(format!("/kv/{key}"), value),
        expect: response.status == if model.store.contains_key(&key) { 200 } else { 201 },
        update: model.store.insert(key, value),
    }
    command size() kind invariant {
        request: http::get("/size"),
        expect: response.body == model.store.len().to_string(),
    }
}
```

- **For:** the quickest to build, because it is close to today's stand-in. The full power of Rust is
  available, everything is type-checked, and the IDE support exists already.
- **Against:** every specification author needs Rust and a compiler, even when the service is written in
  Go or Python. Arbitrary Rust can break determinism unnoticed. The framework sees compiled code, not a
  structure it can inspect.

### 2. A data format (KDL, YAML or TOML) plus an embedded expression language

```kdl
service "kv-store" image="python:3.12-alpine@sha256:…" start="python3 server.py --port {port}"
model { store type="map<string,string>" }
command "put" {
    arg "key" gen="key()"
    arg "value" gen="string(VALUE)"
    request "PUT" "/kv/{key}" body="value"
    expect "response.status == (key in store ? 200 : 201)"
    update "store[key] = value"
}
```

- **For:** the structure is plain data, so it is easy to inspect, and existing parsers and editors work.
- **Against:** all the logic lives in expression strings, with weak error messages, no editor support and
  awkward multi-line code. Models with real logic, such as expiry, quickly become string-heavy.

### 3. An external language with its own parser and a small typed model language

```text
service kv_store {
  image "python:3.12-alpine@sha256:…"
  start "python3" "server.py" "--port" $port
}
model { store: Map<String, String> }
command put(key: Key, value: String from VALUE) {
  send PUT "/kv/{key}" body value
  expect status == (if key in store then 200 else 201)
  then store[key] = value
}
invariant command size() {
  send GET "/size"
  expect body == str(len(store))
}
```

- **For:** designed around the project's concepts (commands, checks, effects, environment), so it reads
  best and gives the best error messages. It has no dependency on a host language, and its structure can
  be fully inspected. Determinism can be enforced by construction.
- **Against:** by far the most work: a grammar, parser, type checker, interpreter, error reporting and
  eventually editor support. All of it must be designed now, so it takes longest to reach a full slice.

### 4. Starlark: a deterministic, hermetic Python dialect, as the host language

```python
kv_store = service(image = "python:3.12-alpine@sha256:…", start = ["python3", "server.py", "--port", PORT])

def initial():
    return {"store": {}}

def put_args(model):
    return {"key": key(model["store"]), "value": string(VALUE)}

def put_check(model, args, response):
    expect(response.status == (200 if args["key"] in model["store"] else 201))
    model["store"][args["key"]] = args["value"]

command("put", args = put_args, request = lambda a: http.put("/kv/" + a["key"], a["value"]), check = put_check)
command("size", kind = "invariant", request = lambda a: http.get("/size"),
        check = lambda m, a, r: expect(r.body == str(len(m["store"]))))
```

- **For:** familiar Python-like syntax, and the parser and interpreter already exist (the `starlark` crate,
  used by Buck2). Starlark is **deterministic and hermetic by design**: there is no I/O, no clock and no
  randomness unless the host provides it, which matches ADR 0008's needs. A specification declares its
  parts through the framework's functions (`service`, `command`, `expect`), so the framework records a
  structure it can inspect. Environment commands, effects and mocks become more such functions.
- **Against:** dynamically typed, so mistakes show up when a specification runs rather than when it is
  loaded. Error messages are partly Starlark's own. Some structure is only known by running the file. The
  project depends on an external language implementation.

## Decision

Specifications are written in **an external language of the project's own**, with its own parser, type
checker and interpreter (option 3). The model language is part of it: a small, typed expression language
for the model's state, the expected responses and the model updates.

- The language is designed for **reading**: commands, expectations, invariants and, later, environment
  and effects are first-class constructs that read as statements of intent.
- It is **deterministic by construction**: it has no I/O, no clock and no randomness. Generators draw
  only through the runtime's choice source.
- A specification is checked when it is loaded (parsing, name resolution and types), and mistakes are
  reported with their location before any SUT starts.
- A loaded specification is a structure the framework can inspect, and it is adapted to the runtime's
  state-machine interface (`pbt_runtime::stateful::StateMachine`). The runtime, shrinking and the corpus
  tests stay unchanged.
- The language is implemented in Rust (ADR 0002), as a new crate.
- A canonical formatter is part of the language from the start.

**Concrete syntax is a separate decision.** It is the most user-facing part of the project, so it gets
its own ADR, with `kv-store` written out in full as the worked example. The sketch under option 3 above
illustrates the kind of language meant here, and is not accepted syntax.

Options 1, 2 and 4 are rejected because each puts something other than intent in front of the reviewer:
Rust syntax and types (option 1), logic inside strings (option 2), or callbacks and dictionaries
(option 4). Option 4 would reach a working DSL soonest, and was the earlier draft of this record. It was
turned down because readability for the reviewer matters more than time to a first version.

## Consequences

- This settles the "Form" and "Model language" questions in `open-questions.md`. Schema import stays open.
- Next comes a syntax ADR for version 1, scoped to `kv-store`. Then a front end (parser, checker,
  interpreter, formatter) and a `kv-store` specification written in the DSL, next to
  `expected.json`.
- Definition of done for version 1: the DSL `kv-store` specification catches all four planted bugs with
  the same results as the Rust stand-in, with plain processes and in VMs, and raises no violation on
  `correct`. The Rust stand-in (`crates/pbt-corpus/src/kv_store.rs`) is then removed.
- Building a language is the largest single cost in the project so far: grammar, parser, type checker,
  interpreter, error reporting, formatter, and later editor support (a language server). Version 1 keeps
  the language as small as `kv-store` allows.
- Error messages are part of the product. The DSL's front end and the open "Failure output" question
  should be designed together, so that failures are reported in the specification's own terms.
- Every later feature (environment commands, time, effects, mocks, GraphQL) needs language design as well
  as runtime work. It is designed with the corpus entry that needs it.
