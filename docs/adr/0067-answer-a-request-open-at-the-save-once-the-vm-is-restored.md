# 0067. Answer a request open at the save once the VM is restored

- **Status:** Accepted
- **Date:** 2026-11-30
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0037](0037-imitate-infrastructure-through-an-interface-users-can-implement.md),
  [0038](0038-imitated-infrastructure-in-the-dsl.md),
  [0041](0041-run-several-services-together.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md); open question "State reset
  between test cases"

## Context

A service in a VM is started once, saved, and restored before every test case (ADR 0007, 0041). The
imitated dependencies do not exist while it starts: each test case starts its own, and the network
forwards to them only after the restore. A connection the service opens to one while it starts is refused.

Measured on the loyalty corpus entry, whose orders service long-polls an imitated SQS queue with the AWS
SDK for Go:

- The service's first `ReceiveMessage` is refused a few milliseconds before the save. The SDK retries a
  refused connection after a backoff, and the VM is saved during it.
- Every restore resumes that backoff with the same time left. The first receive of every test case came
  1,278–1,320 ms after the restore, in every test case traced. Until then a message the test case hands to
  the queue waits, and the step waits for the service to take it.
- On the bug `expiry-from-now`, waiting for the imitations to settle was 80% of the time of a test case,
  and restoring the VMs 15%. Waiting in the step that delivers the first message accounted for most of it.
- The time left depends on the SDK's random backoff and on when the save lands, so it changes from one
  run to the next while staying the same within a run.

Besides the cost, every test case starts with the service in a state the real system would rarely be in:
just refused, and backing off.

Any client that sees an error backs off. The AWS SDK for Go v1.47 retries a refused or reset connection
after a random delay of up to 2 s for the first retry; most HTTP clients and SDKs do something similar.
So the request open at the save must not end in an error after the restore.

## Options considered

1. **Leave it.** Every test case of a service that calls an imitation while it starts pays the backoff
   left at the save, up to seconds, different in each run.
2. **Start the imitations before the save.** Before a save the network closes every forwarded
   connection, so that none is open whose other end belongs to the run (ADR 0045). The client sees the
   close as an error and is saved backing off, as now.
3. **Wait to save until the service stops calling.** A consumer polls forever, and a backoff may last
   20 s, so there may be no quiet moment.
4. **Hold the connection open at the save, and reset it after the restore.** Prototyped: while saving,
   the network accepts connections to the imitated dependencies and does not answer them, so the client is
   saved waiting for an answer rather than backing off; after the restore, the new network sends a SYN on
   each such connection, the guest answers with an acknowledgement (RFC 5961), and the network resets the
   connection at the sequence number it gives. The client sees the reset as an error and backs off again.
   The wait per step rose from 33 ms to 124 ms, and a test case from 850 ms to 2,360 ms.
5. **Hold the connection open at the save, and answer the request on it after the restore.** As option 4,
   but the network keeps the bytes of the request it read, and after the restore takes the connection over:
   the guest's acknowledgement gives both sequence numbers, the network sends the request to the test
   case's imitation, and writes the answer back on the guest's connection. The client sees its request
   answered, as from a slow server, and goes on.
6. **Restart the services before every test case instead of restoring them.** No state survives, but a
   test case pays every service's start, which ADR 0007 chose the restore to avoid.

## Decision

We will hold a connection to an imitated dependency open at the save, and answer the request on it once
the VM is restored (option 5).

- While a service starts for its save, the VM's network accepts connections to the imitated dependencies
  and reads what the service sends, without answering. What it read, and the guest's side of each
  connection, are kept with the saved state.
- After a restore, the network makes the guest acknowledge each such connection, sends the request read
  at the save to the test case's imitation, and writes the answer to the guest on that connection, then
  closes it as the imitation does.
- A connection on which the service sent nothing is reset, as ADR 0045 resets an idle one.

Prototyped on the loyalty entry, in a VM:

| | Before | After |
|---|---|---|
| `correct`, 30 test cases: a test case | 850 ms | 513 ms |
| `correct`: waiting for the imitations, per step | 33 ms | 11 ms |
| `expiry-from-now`, 1,159 test cases with shrinking: the run | 1,538 s | 433 s |
| `expiry-from-now`: a test case | 1,314 ms | 373 ms |

Shrinking `expiry-from-now` took the same path before and after: the same runs, the same cases accepted
and the same shrunk case. A test case's time is now mostly restoring its VMs (199 ms of 373 ms) and the
imitations' fixed quiet period at the end of each step (ADR 0037).

Still open:

- A request the network had read only in part at the save is sent as far as it was read.
- The network ignores the guest's receive window and never retransmits, which holds while the link
  loses nothing and answers are small.
- Connections to run dependencies (ADR 0045) and between services (ADR 0041) are closed before the
  save, as before.

## Consequences

- A service that calls an imitation while it starts begins each test case with that call answered, as if
  the dependency had been slow, instead of backing off. The test case does not wait for the backoff.
- The network carries a minimal TCP sender of its own for the connections it takes over: smoltcp cannot
  adopt an established connection. The link to the guest loses nothing, which keeps it small.
- The first answer of each such connection comes from the test case's imitation, at the start of the test
  case, and is part of it: the imitation sees the request as made at the start of the test case.
- The time spent waiting for a VM's services to settle is measured by `PBT_TIMINGS`, so the gain can be
  checked on any specification.
- The open question "State reset between test cases" gains a fact: a saved state captures what the
  service's clients were waiting for, and a restore must give them something that is not an error.
