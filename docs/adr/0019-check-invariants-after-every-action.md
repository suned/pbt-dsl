# 0019. Check invariants after every action

- **Status:** Accepted; `sum of` and the condition on every element become `sum(…)` and `all(…)`, and `for each` filters with `if`, by [0040](0040-make-the-dsl-s-syntax-consistent.md)
- **Date:** 2026-10-28
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0012](0012-syntax-of-the-dsl-version-1.md), [0014](0014-command-line-interface.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [open questions: DSL](../open-questions.md#dsl)

## Context

In versions 1 and 2 (ADRs 0012 and 0015) an invariant is one request and a check of its response, "performed
like any other action, so it can appear anywhere in a test case". That was a choice of scope for version 1,
not an argued one. It makes an invariant an action that changes nothing and reports its failure under
another name. The README's glossary says what an invariant is: "a rule that must hold after every action,
checked against the SUT, the model, or both".

kv-store's only invariant, `size`, is an action in all but name. "`GET /size` reports `count(store)`" is a
read whose response the model predicts, exactly as accounts' `get` is, and nobody calls `get` an invariant.
SPEC.md's invariant, that `/size` equals the number of keys `GET` answers `200` for, relates two
observations of the service; the model already connects them, because `get` and `size` are each checked
against it.

`corpus/accounts/SPEC.md` lists things that hold after any sequence of requests and that `accounts.pbt`
cannot state:

1. **No balance is negative**, and **the balances of all open accounts add up to all deposits minus all
   withdrawals**. The service has no request that reports either, so they are properties of the model. A
   model that obeys them does not test the service, because every response is already compared with the
   model. They catch mistakes in the specification that no response shows at once: a `transfer` that
   forgets `afterwards balances[source] becomes …` creates money. Today that shows up as a `response`
   violation against the correct service, at a later step that reads `source`. A mistake that the service
   shares, such as both allowing an overdraft, is not caught at all. Stating these needs statements about
   every element of a state and sums over a state, which the expression language lacks.
2. **Every open account's balance, as `GET` reports it, is its balance in the model.** This compares the
   service with the model across many requests, one per account, and an invariant is one request.
3. **No request returns a `5xx` status.** This is a rule over the response of every action, not an
   observation of its own.

No planted bug needs any of them: every bug in `accounts` changes a response that some action already
checks exactly, and all five are caught (ADR 0015).

## Options considered

### 1. Invariants that send a request

A search for one that an action does not already cover found none:

- **Every account's `GET` matches the model**, after every step. The model's frame rule already says that
  untouched accounts are unchanged, and any later `get` checks it. Checking after every step reports the
  failure one step earlier, at one request per account per step.
- **Two observations that agree with each other**: `/size` and the keys, a list endpoint and the single
  `GET`s. With a model, each is checked against the model, and the relation follows. Only a specification
  without a model would need it, and the DSL has none.
- **A health check.** A crash already fails the next action.
- **A self-check endpoint**, such as a database's integrity check. Internal corruption can stay invisible
  in ordinary responses, and the model cannot predict it. An action that expects it to pass catches it
  whenever it is drawn, and shrinking cuts the case to the step that broke it. It misses only corruption
  that something in the background repairs before the check is drawn.

Checking a request after every step also has a cost of its own. A request disturbs the service even when
it only reads: it can flush a buffer, warm a cache or update an access order. With an observation after
every step, the service never sees two actions back to back, and a bug that needs two writes with no read
between them is hidden.

- (a) **Chosen like an action**, as now. An action under another name.
- (b) **After every action.** Reports earlier, at the cost above.
- (c) **None. Anything that sends a request is an action.** An invariant is what can be checked after
  every action without disturbing the service: the model now, and later the effects on the environment
  and the resource bounds that ADR 0011 lists, which the framework observes from outside the service.

### 2. Properties of the model

- (a) **Leave them out.** SPEC.md's claims stay prose.
- (b) **An invariant is a list of conditions on the model**, checked before the first action and after
  every action.
- (c) Check them statically. Proving that every action preserves a condition needs a solver, and its
  failures are hard to explain. Out of reach for now.

**Binders.** Expressions need a statement about every element of a state and a sum over one, both over a
map's keys, as `in` already is:

- (i) **One binder, written after the expression, as mathematics writes it:**
  `balances[id] >= 0 for each id in balances` holds when the condition holds for every key, and
  `sum of balances[id] for each id in balances` adds the values. `sum of` is the only aggregator; a
  condition needs none. "Some element" would be `for some id in balances`, if it is ever needed. The
  reader meets `id` before its binding, which is fine on one line.
- (ii) A binder for each kind: `every id in balances satisfies balances[id] >= 0` next to the sum above.
  Reads as English, but two constructs that bind a name, written in opposite orders.
- (iii) `for every id in balances: …` (a colon used nowhere else), or `all(…)` with a lambda (machinery in
  front of the reviewer).

For the sum, a shorter `total of balances` reads well but is ambiguous: a map of integer ids to integer
balances could be summed over either. `sum(values(balances))` adds a function that only exists to be
passed to another.

`deposits minus withdrawals` is not in the model today. It is a state like any other, `state net = 0`, that
`deposit` and `withdraw` change with `becomes`.

### 3. Whom a failed model invariant blames

The model holds values the service returned, through `any` bindings: accounts keeps the ids it was given
in `issued`, and as keys of `balances`. A model invariant that reads such a value can fail because of the
service. One that reads only values the specification computed, as accounts' balances are, fails only
because of the specification.

- (a) **An `invariant` violation**, whatever the invariant reads. The report names the invariant, the step
  after which it failed and the state, so a reader can tell which it was. The exit code does not.
- (b) **The checker traces where each value came from**, and a failure that depends on no response value is
  a `specification` mistake (exit code 2). Precise, but the front end gains a data-flow analysis.
- (c) **Invariants may only read values the specification computed.** Always a `specification` mistake,
  but `issued`-style invariants become impossible.

### 4. A rule over every response

- (a) **Not an invariant.** The README's glossary already calls "never returns 5xx" a *property*: a rule
  that holds for every generated input. Today it is redundant whenever every outcome states its status,
  as in `accounts`: a `5xx` already fails the `expect`. It matters when an outcome leaves the status
  unchecked, and above all for invalid inputs and for actions derived from a schema, where most responses
  are not stated one by one. It belongs with the generation language, which decides invalid inputs.
- (b) A service-level rule now, such as `every response: status < 500`. It would check nothing in the
  current corpus.

## Decision

1c, 2b with binder (i), 3a, 4a.

- **An invariant is a rule checked before the first action and after every action, without disturbing the
  service.** For now that is a list of conditions on the model, one per line, all of which must hold. An
  invariant may not send a request; `pbt check` reports one that does and suggests an action. The
  framework never chooses an invariant. It checks every one, in the order they are declared, after each
  action whose response met its expectations, and the first that fails ends the test case.
- **A failure is an `invariant` violation** (exit code 1, ADR 0014). The report names the invariant, the step
  it followed and the state it read.
- The expression language gains one binder, `<expression> for each <name> in <collection>`. On a
  condition it holds when the condition holds for every element; `sum of` before an integer expression
  adds its values. The bound name ranges over a map's keys or a set's elements, and is in scope only in
  that expression. Two rules keep it unambiguous:
  - `for each` binds most loosely: it takes the whole expression on its left, so
    `a >= 0 and b > 1 for each id in s` states both conditions for every element. A narrower scope needs
    parentheses. `sum of` takes the expression up to its `for each`, so in
    `sum of balances[id] for each id in balances = net` the sum is compared with `net`.
  - The collection after `in` is a name, possibly indexed, without operators. `= net` above can then only
    compare the sum.
- **Comparing the service with the model over several requests is done with actions.** No loop over
  requests, and no service-level rule over responses; "no `5xx`" is a property, for the generation
  language.

kv-store's `size` becomes an action:

```text
action size() {
  request http GET "/size" on api
  expect status 200, body "{count(store)}"
}
```

`accounts.pbt` gains:

```text
// All deposits minus all withdrawals; transfers move money but do not change it.
state net = 0

invariant no_negative_balance {
  balances[id] >= 0 for each id in balances
}

invariant balances_add_up {
  sum of balances[id] for each id in balances = net
}
```

and `afterwards net becomes net + amount` in `deposit`'s success rule, `afterwards net becomes net - amount`
in `withdraw`'s. Everything under "State" in SPEC.md is then in the specification except "no `5xx`".

## Consequences

- `invariant` means one thing: a rule that holds after every action and that observing does not disturb.
  Effects on the environment and resource bounds, when they are designed, are invariants in this sense:
  the framework sees them from outside the VM, without a request.
- This changes the meaning of `invariant` in ADRs 0012 and 0015, which are accepted. When this record is
  accepted, both status lines record that ADR 0019 replaces their invariants.
- kv-store's `size-overcount` becomes a `response` violation, with the same three-step minimal case;
  `expected.json`, kv-store's SPEC.md ("an invariant") and the corpus README's coverage column change with
  it. The corpus then has no planted bug that an invariant catches. ADR 0004 asks for coverage of every kind
  of violation, so a later entry, or an `accounts` variant, needs a bug that only a model invariant over
  service values reveals.
- ADR 0014 says "an agent can tell from the exit code alone whether to fix the service, the specification or
  the setup". A model invariant that reads only values the specification computed fails only because of
  the specification, yet exits with 1. accounts' two invariants are of that kind. 3b is the way to restore
  the exit code's meaning, if the report alone proves not to be enough.
- A model invariant is checked after the action's response. A mistake that the response already
  contradicts, such as a `withdraw` without its rule for insufficient funds, is still a `response`
  violation at that step. The test of this record is a variant of `accounts.pbt` whose `transfer` forgets to
  change `source`: against the correct service it fails `balances_add_up` at the transfer. The five planted
  bugs must still be caught with their known minimal cases.
- `for each` and `sum of` run after every step and are linear in the size of a state, which test cases keep
  small. `net` is state kept only to state an invariant, which the language cannot mark; acceptable while it
  is one line.
- This settles the open question on invariants: over the model with this record, and over several requests
  with actions. A self-check endpoint whose corruption something in the background repairs is the one case
  found where an action is not enough; it is reopened if a corpus entry has one.
