# 0056. Report which rules a run reached

- **Status:** Accepted
- **Date:** 2026-11-25
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0018](0018-favour-boundary-values-when-generating-integers.md),
  [0028](0028-generate-structured-and-invalid-input.md), [0031](0031-imitated-dependencies-in-the-dsl.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md); open questions "What a run reached",
  "Exhaustiveness checking", "Weights and asked-for boundary values"

## Context

A run that passes says nothing of what its test cases did. A rule that no test case reached looks the same
as one that held every time it was reached, and so do its effect lines and `afterwards` lines.

A specification of a real system showed what that costs. Its journey, a referral from a shared link to
both sides being paid, takes eight to ten dependent steps, and the specification passed 200 and 300 test
cases more than once. Whether that meant anything was found out by hand: by copies of the specification,
each with one line broken on purpose and the actions its path did not need removed, run to see whether
they failed, with a second seed when the first did not.

- One phase of the work took eight runs of such copies, each of minutes to an hour in VMs.
- One copy had not reached its rule after 500 test cases with one seed, and reached it in test case 248
  with another.
- The specification as written reaches the read after payout only rarely. Nothing in its runs said so.

Every author of a specification with a long journey would have to do the same, and most will not. A
measure of what was reached is also what deciding on weights or asked-for values (ADR 0018, ADR 0028)
needs first: which rules are rare, and by how much.

What is reached is known only while running. Which rules can apply at all, from the `random` definitions,
is the static question the open question on exhaustiveness checking asks, and is not this record's.

## Options considered

1. **What is counted.**
   - (a) Actions: how often each was chosen. Cheap, but an action that is chosen often can still almost
     never reach the rule that matters, as delivering a filled buy almost never finds a referral to pay.
   - (b) **Rules**: for each action, each of its `when` rules and its `otherwise`, and for an action
     without rules, the action. A rule's effect and `afterwards` lines apply exactly when it does, so a
     rule reached is a measure of them too, except a `for each` over nothing.
   - (c) Every line. More than (b) only for `for each` lines and conditions inside a line, at the cost of a
     report as long as the specification.
2. **The unit.**
   - (a) Steps: how many times the rule applied. Inflated by one test case that repeats an action.
   - (b) **Test cases**: in how many test cases the rule applied at least once. That is what reach means
     when choosing how many test cases to run: a rule met in 2 of 300 is rare whatever each one did.
3. **Which test cases count.**
   - (a) **The test cases the run generated**, not shrinking's attempts or the replay that confirms a
     failure, which repeat one case.
   - (b) Every execution. Distorted by shrinking, which runs one failing case hundreds of times.
4. **Dependencies imitated from their specification** (ADR 0031) apply their own rules, when a service
   calls them.
   - (a) Left out.
   - (b) **Counted the same way, listed under the dependency's name**: whether the service ever asked for
     a collection that is missing is as much a question of reach as any of its own.
5. **How a rule is named in the report.** Rules have no names.
   - (a) By position, `pay` rule 4. Has to be counted out in the file.
   - (b) **By its condition, as written**, under its action, which is named with its line, as
     `pay  (referrals.pbt:455)`. The conditions of one action tell its rules apart, and need no new syntax.
   - (c) A name written on each rule. New syntax for every rule, to serve a report.
6. **When it is shown.**
   - (a) **After a run that passes**, below its result. After a failure, the failure is the news, and what
     the cases before it reached says little.
   - (b) Only when asked for, with a flag. A rule never reached is exactly what nobody thinks to ask about.
7. **Requiring a rule to be reached**, failing the run otherwise.
   - (a) **Not yet**: report first, and learn from reports which rules authors would require and how,
     before adding syntax or a flag for it.
   - (b) A flag to `pbt run` that fails a run in which any rule was never reached. Too blunt for a
     specification with rules that are meant to be rare, such as an error from a country no market
     takes.
   - (c) A mark on a rule. New syntax, decided better once (a) has been used.

## Decision

1b, 2b, 3a, 4b, 5b and 6a; 7a, leaving requirements open.

After a run that passes, `pbt run` shows, for each action of the specification and of each dependency
imitated from its specification, each rule and the number of the run's test cases that applied it. For the
referral specification it would read like this, with numbers and lines made up for the example:

```text
api, link, link_events, core: no violation in 200 test cases

  How many of the 200 test cases applied each rule:

  share  (referrals.pbt:325)
     48  when mine in links
     71  when collection == "missing"
    152  otherwise

  pay  (referrals.pbt:455)
     93  when milestone["kind"] == "kyc"
    141  when user not in referrals
      6  when referrals[user]["paid"]
      1  when referrals[user]["sharer"] in excluded
      4  otherwise

  my_referral_grant  (referrals.pbt:565)
    160  when person not in referrals
      0  when referrals[person]["paid"]
      9  otherwise

  legal_entity: get_person_profiles  (legal-entity.pbt:12)
     17  (no rules)
```

A count is of test cases, not steps, so an action's counts need not add up to the run's: one test case
may apply several of its rules, or never perform it.

### Rules

- **A rule is applied** in a step when it is the rule that matched. An action without rules has one, the
  action itself. A delivery's action (ADR 0038) is applied like any other.
- **A test case counts once** for each rule it applied, however many times. Only the test cases the run
  generated count: shrinking's attempts and the replay of a failure do not.
- **The report** lists actions in the order the specification declares them, each with its line and
  then its rules in order, one to a line: the count first, then the rule as written, `when` and its
  condition or `otherwise`, the condition shortened when long. A rule no test case applied shows `0`, and
  nothing more: making such lines stand out, as with colour, is left to how output is presented. The
  actions of a dependency imitated from its specification follow, named `<dependency>: <action>`.
- **It is shown after a run that passes**, and does not change the run's result or exit status.

## Consequences

- An author sees at once whether a long journey was reached, and how often, without copies of the
  specification broken on purpose. A rule never applied is visible in every run that passes.
- The report is the measure that weights, asked-for values or a requirement to reach a rule would be
  judged by, when they are decided.
- The interpreter records, for each step, which rule matched; the runner keeps a count per rule for the
  run's generated test cases. Neither changes what a test case does.
- The open question "What a run reached" is settled except for requiring a rule to be reached, which stays
  open there. The open question on exhaustiveness checking keeps its static half, and loses the run-time
  report, which this record decides.
- Machine-readable output stays with the open question on failure output.
