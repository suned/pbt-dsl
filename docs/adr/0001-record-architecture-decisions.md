# 0001. Record architecture decisions

- **Status:** Accepted
- **Date:** 2026-10-26
- **Deciders:** project owner
- **Related:** [AGENTS.md](../../AGENTS.md)

## Context

Much of the work on this project will be done by coding agents across many separate sessions. An agent
starts each session without memory of earlier ones. Without a written record, a later session cannot tell a
deliberate choice from an accident. It will then either reverse good decisions or re-argue settled ones.
Human contributors have the same problem, only more slowly.

## Options considered

1. **No formal record; rely on code and commit messages.** Costs nothing, but the reasoning and the rejected
   alternatives are lost, and they are what a later session needs most.
2. **One living design document.** Easy to read, but it gets rewritten over time. It loses the history of
   why things changed, and concurrent edits conflict.
3. **Architecture decision records (ADRs).** Small, numbered, immutable files, one per decision, kept in the
   repository next to the code. Cheap to write and easy to cite. Needs an index to stay navigable.

## Decision

We will record architecturally significant decisions as ADRs in `docs/adr/`, using
[`template.md`](template.md), numbered sequentially (`NNNN-kebab-case-title.md`), and listed in the index in
[`README.md`](README.md).

Undecided questions are kept in [`docs/open-questions.md`](../open-questions.md) until an ADR settles them.

[`AGENTS.md`](../../AGENTS.md) tells agents when to write an ADR and how to handle existing ones.

## Consequences

- Each agent session can rebuild context from the README, the ADR index and the open questions.
- Changing a decision takes a new superseding ADR, which keeps the history readable.
- Small overhead for every significant decision. AGENTS.md says what does *not* need an ADR to keep this
  overhead low.
