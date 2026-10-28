# 0019. Check invariants after every action

- **Status:** Proposed
- **Date:** 2026-10-28
- **Deciders:** project owner (pending)
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md), [0006](0006-layout-of-a-reference-corpus-entry.md),
  [0012](0012-syntax-of-the-dsl-version-1.md), [0014](0014-command-line-interface.md),
  [0015](0015-syntax-of-the-dsl-version-2.md), [open questions: DSL](../open-questions.md#dsl)

## Context

In versions 1 and 2 (ADRs 0012 and 0015) an invariant is one request and a check of its response, "performed
like any other action, so it can appear anywhere in a test case". That was a choice of scope for version 1,
not an argued one. It makes an invariant an action that changes nothing and reports its failure under
another name. The README's glossary says what an invariant is: "a rule that must hold after every action,
checked against the SUT, the model, or both". Because it is drawn like an action, kv-store's `size` catches
`size-overcount` only when the framework happens to choose it after the second `put`, and the minimal case
needs a step whose only purpose is to look.

`corpus/accounts/SPEC.md` also lists things that hold after any sequence of requests and that `accounts.pbt`
cannot state:

1. **No balance is negative**, and **the balances of all open accounts add up to all deposits minus all
   withdrawals**. The service has no request that reports either, so they are properties of the model. A
   model that obeys them does not test the service, because every response is already compared with the
   model. They catch mistakes in the specification that no response shows at once: a `transfer` that
   forgets `afterwards balances[source] becomes …` creates money. Today that shows up as a `response`
   violation against the correct service, at a later step that reads `source`, and blames the service. A
   mistake that the service shares, such as both allowing an overdraft, is not caught at all. Stating these
   needs statements about every element of a state and sums over a state, which the expression language
   lacks.
2. **Every open account's balance, as `GET` reports it, is its balance in the model.** This compares the
   service with the model across many requests, one per account, and an invariant is one request.
3. **No request returns a `5xx` status.** This is a rule over the response of every action, not an
   observation of its own.

No planted bug needs any of them: every bug in `accounts` changes a response that some action already
checks exactly, and all five are caught (ADR 0015).

## Options considered

### 1. When an invariant with a request is checked

- (a) **Chosen like an action**, as now. It is then an action under another name, and whether a broken
  state is observed depends on when it is drawn.
- (b) **After every action**, and before the first. An invariant then means what the glossary says, and a
  failure is reported at the step that broke the state, so minimal cases lose the step that only looked. It
  costs one request per invariant per step, which roughly doubles kv-store's requests. And the service never
  sees two actions back to back: a request that only reads can still flush a buffer, warm a cache or update
  an access order, so a bug that needs two writes with no read between them would be hidden. An author who
  wants the service observed only now and then writes an `action` with no `afterwards`, which is what (a)
  was.
- (c) Chosen like an action, and also once at the end of every test case. Cheaper than (b) and keeps the
  order of requests, but an invariant would still be checked only some of the time, under the same word.

### 2. Properties of the model

- (a) **Leave them out.** SPEC.md's claims stay prose, and a model that breaks them is caught only when a
  response disagrees with it, reported against the service.
- (b) **An invariant without a request is a condition on the model.** Its body is one or more conditions,
  checked on the same schedule as every other invariant. A failure is a mistake in the specification
  (`Kind::Specification`, exit code 2 under ADR 0014), shrunk like a violation, never a violation by the
  service.
- (c) The same, with its own keyword (such as `always`). With 1b both kinds of invariant are checked at the
  same time and differ only in what they read, so a second keyword would mark a difference the reader can
  already see: whether there is a `request`.
- (d) Check them statically. Proving that every action preserves a condition needs a solver, and its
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

### 3. Comparing the service with the model over many requests

- (a) **Leave it to actions.** `get` with `id from one of balances` already compares one account, chosen
  at random, at random points. Corruption of any account shows up the next time an action reads it.
- (b) **A loop in an invariant:** `for each id in balances { request …; expect … }`. With 1b, every
  account is compared after every step, at one request per account per step, and the language gains a loop.

### 4. A rule over every response

- (a) **Not an invariant.** The README's glossary already calls "never returns 5xx" a *property*: a rule
  that holds for every generated input. Today it is redundant whenever every outcome states its status,
  as in `accounts`: a `5xx` already fails the `expect`. It matters when an outcome leaves the status
  unchecked, and above all for invalid inputs and for actions derived from a schema, where most responses
  are not stated one by one. It belongs with the generation language, which decides invalid inputs.
- (b) A service-level rule now, such as `every response: status < 500`. It would check nothing in the
  current corpus.

## Decision

1b, 2b, 3a, 4a. **An invariant is checked before the first action and after every action.** Anything the
framework chooses is an action.

- **Invariants with a request** keep their syntax and their `invariant` violation. The framework no longer
  chooses them; it performs every one, in the order they are declared, after each action whose response
  met its expectations. The first that fails ends the test case.
- **Invariants without a request** are a list of conditions on the model, checked on the same schedule
  before those with a request. A failure is a `specification` mistake: it is shrunk like a violation and
  `pbt run` exits with 2. `pbt check` reports an invariant that mixes a request and bare conditions.
- The expression language gains one binder, `<expression> for each <name> in <collection>` (binder i). On a
  condition it holds when the condition holds for every element; `sum of` before an integer expression
  adds its values. The bound name ranges over a map's keys or a set's elements, and is in scope only in
  that expression. Two rules keep it unambiguous:
  - `for each` binds most loosely: it takes the whole expression on its left, so
    `a >= 0 and b > 1 for each id in s` states both conditions for every element. A narrower scope needs
    parentheses. `sum of` takes the expression up to its `for each`, so in
    `sum of balances[id] for each id in balances = net` the sum is compared with `net`.
  - The collection after `in` is a name, possibly indexed, without operators. `= net` above can then only
    compare the sum.
- **No loop over requests**, and no service-level rule over responses, until a planted bug needs one.
  Both stay in `open-questions.md`, the second as part of the generation language.

kv-store's specification does not change: `size` is now checked after every step. `accounts.pbt` gains:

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

- `invariant` means one thing: it holds after every action. What it reads decides only whom a failure
  blames: the service if it sends a request, the specification if it reads the model alone.
- This changes the meaning of `invariant` in ADRs 0012 and 0015, which are accepted. When this record is
  accepted, both status lines record that ADR 0019 changes how invariants are scheduled.
- kv-store's `size-overcount` is found after the second `put`, without drawing `size`. Its minimal case in
  `expected.json` becomes two steps, with the failure after step 1. A failure in an invariant has to name
  the invariant and the step it followed; ADR 0006's layout of `expected.json` gains that, and the corpus
  harness compares it.
- A test case sends one more request per invariant with a request, per step. kv-store's run time and
  shrink attempts must be measured again (`crates/pbt-dsl/tests/detection.rs`); ADR 0018's figures for it
  will change.
- A specification with an invariant that sends a request never lets the service see two actions back to
  back. `docs/language.md` must say so, and point to an action with no `afterwards` for an observation that
  should only happen now and then.
- Model invariants are checked after the action's response. A mistake that the response already
  contradicts, such as a `withdraw` without its rule for insufficient funds, is still a `response`
  violation at that step. The test of this record is a variant of `accounts.pbt` whose `transfer` forgets to
  change `source`: against the correct service it gives exit code 2, at the transfer. The five planted bugs
  must still be caught with their known minimal cases.
- `for each` and `sum of` run after every step and are linear in the size of a state, which test cases keep
  small. `net` is state kept only to state an invariant, which the language cannot mark; acceptable while it
  is one line.
- The open question on invariants narrows to invariants over several requests, to be decided with the
  corpus entry that needs one. "No `5xx`" moves to the generation language question.
