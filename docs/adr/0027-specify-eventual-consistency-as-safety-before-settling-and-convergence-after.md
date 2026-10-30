# 0027. Specify eventual consistency as safety before settling and convergence after

- **Status:** Proposed
- **Date:** 2026-10-30
- **Deciders:** project owner
- **Related:** [0004](0004-verify-framework-with-planted-bug-corpus.md),
  [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0019](0019-check-invariants-after-every-action.md), [0020](0020-time-in-the-dsl.md),
  [0025](0025-control-the-service-s-infrastructure-within-its-contract.md),
  [open questions: settled state, contracts weaker than one service](../open-questions.md#dsl)

## Context

Many services are eventually consistent: a write is acknowledged before every read can see it. A resource
that is stored is found by a search only once an index has caught up, or a read served by a replica lags
behind the primary. The intended behaviour is "a read eventually returns what was written", and
[ADR 0019](0019-check-invariants-after-every-action.md)'s model, where each request has one expected
response, cannot state it.

"Eventually" is a liveness property: no finite run shows it violated, because the next attempt might
succeed. A test has to replace it with a point at which the write must be visible. The usual one, retrying
the read until a timeout in real time, is slow, flaky, does not replay from a seed and shrinks badly
([ADR 0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md)).

The framework is in a position to do better. It owns the service's clock
([ADR 0020](0020-time-in-the-dsl.md)), and [ADR 0025](0025-control-the-service-s-infrastructure-within-its-contract.md)
proposes that it control replication and message delivery as choices, so it can know what is pending and
deliver it when it chooses. ADR 0025 leaves open how a specification states what holds once the system has
settled, and the contracts weaker than behaving as one service, eventual consistency among them.

Bugs in such services fall into two groups. Some break what a read may return *before* the system settles:
a deleted resource reappears, a read returns an older version than one the same client has already seen,
a value shows up that was never written. Others break *convergence*: an update is never propagated, so the
system settles in the wrong state. A test that only checks after settling misses the first group, and one
that only retries reads misses most of it too, because the infrastructure is fast.

## Options considered

1. **Retry a read until it matches or a real-time timeout passes.** Familiar and needs no model change.
   Slow, flaky, not replayable, checks only convergence, and the timeout is a guess.
2. **A bound in virtual time.** The write must be visible once a stated duration has passed on the
   service's clock, which the framework moves (ADR 0020). Deterministic, but only where the lag is driven by
   the clock (a periodic sync, an expiry), not by work the service does as fast as it can.
3. **Settle, then check.** The framework brings the system to a state where nothing is pending, by
   delivering everything held back (ADR 0025), moving the clock past any stated bound, and waiting until
   the service is idle, and the write must then be visible.
4. **Split the contract into safety and convergence.** Safety is checked after every action, settled or
   not: the model describes the set of responses the consistency contract allows, not one. Convergence is
   checked after settling (option 3), or after a virtual-time bound (option 2).

## Decision

Option 4, if accepted, with settling (option 3) as the main way to check convergence and a virtual-time
bound (option 2) where the lag is driven by the clock. Retrying in real time (option 1) is rejected.

What a specification must be able to express, without fixing how it is written:

- **A write that is acknowledged but not yet visible**, so the model holds both what has been accepted and
  what a read may already see.
- **The responses a read may return before settling**, as a set the model computes: for plain eventual
  consistency, any state between the last settled one and the latest write; narrower for stronger
  contracts such as read-your-writes, monotonic reads or staleness within a bound. A response outside the
  set fails like any other.
- **Settling**, as something the framework chooses to do between requests, in the way an action that moves
  `now` changes the environment without a request (ADR 0020). It shrinks towards happening at once, so a
  shrunk failure keeps a read before settling only when the failure needs it.
- **What holds once settled**, checked after the framework settles the system.

Where the pending work is in infrastructure the framework controls (ADR 0025), what is pending is known
and settling is exact. Where it is inside the service, such as a background thread, the framework cannot
see it; settling then relies on the clock and on detecting that the VM is idle, or on a hook the service
provides. Which of these is supported is left open.

How each of these is written is left to a later ADR, with a corpus entry first
([ADR 0004](0004-verify-framework-with-planted-bug-corpus.md)): a service whose reads are served from
state updated asynchronously, such as a store with a search index, with bugs in both groups above: an
update never re-indexed, a delete that is not propagated so the resource reappears, reads that go
backwards, and a resource visible before its write is acknowledged.

## Consequences

- Eventual consistency becomes testable deterministically and shrinkably, and the report can name the
  departure that caused a failure ("the read came before the index caught up").
- Models become nondeterministic: an action's check accepts a set of responses. This is the same kind of
  check that searching for an order of overlapping requests needs (the concurrency question), and the two
  should share it.
- Settling depends on ADR 0025's control of infrastructure, or on idle detection in the VM, neither of
  which exists yet. Until then only the virtual-time bound is available.
- Settles in part the open questions on settled state and on contracts weaker than one service, once
  accepted. New questions: how the framework detects that a service with internal asynchrony is idle, and
  whether a specification may say how often settling should be held back.
