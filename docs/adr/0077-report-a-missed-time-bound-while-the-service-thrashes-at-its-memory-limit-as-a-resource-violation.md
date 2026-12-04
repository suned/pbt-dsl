# 0077. Report a missed time bound while the service thrashes at its memory limit as a resource violation

- **Status:** Proposed
- **Date:** 2026-12-03
- **Deciders:** project owner
- **Related:** [0030](0030-resources-in-the-dsl.md),
  [0074](0074-run-ci-on-github-s-x86-64-linux-runners-a-job-for-each-corpus-entry.md),
  open questions "How noisy time is in a VM" and "How fast the host is"

## Context

ADR 0030 runs a service under its `memory_limit` as a hard limit, as a container's: the kernel first
reclaims what it can, such as the page cache, and kills the service if that is not enough, which is a
`resource` violation of the action that was running. A service's own files, its interpreter's code
among them, are page cache charged to it, so they are what the kernel reclaims.

A service whose own memory grows to its limit therefore loses its code before it is killed. Every
instruction it fetches from an evicted page reads it again from its disk, and the kernel does not kill it
while evicting pages still frees memory. The service thrashes: it is alive but does little, and a request
can take seconds. Whether it thrashes for long, or is killed at once, depends on how fast the disk is.

On CI (ADR 0074), with Firecracker's slower block devices, `canvases`' `delete-keeps-pixels` and
`undo-history`, which grow towards the limit, missed time bounds instead of being killed: a test case
failed with a `timeout` violation, of another kind than the bug's, and shrinking found larger cases.
Measured on 2026-12-03: of 206 requests that timed out in those two tests, 144 did so while the service's
memory was at its limit (33.4 of 33.5 MB, 31 MB of it the service's own), and the cgroup had read some
9,000 evicted file pages again. On macOS they are killed before any bound passes. Loosening bounds only
moved the timeout to another request, up to one bounded at 500 ms.

## Options considered

1. **Loosen time bounds.** Tried: a thrashing service misses any bound.
2. **Kill the service from the guest agent when it thrashes**, as a user-space OOM killer such as
   `systemd-oomd` does from pressure stall information. The guest kernel has no pressure stall
   information, and a kill on a guess ends test cases that would have passed.
3. **Keep the service's files out of its memory**, by reading the image's files into the page cache of
   another cgroup before the service starts, so that the limit holds only what the service makes. Changes
   what `memory_limit` means (ADR 0030 charges everything, as a container does), and costs the guest
   memory for every file of the image.
4. **Explain a missed time bound by thrashing.** When a step misses a time bound, and during that step
   the service reached its limit and read evicted files again, report the step as the service needing
   more memory than its limit, a `resource` violation, rather than as slow.
5. **Report thrashing itself as a `resource` violation**, whether or not a bound is missed, as needing
   more than the limit. Partly reverses ADR 0030, under which the page cache does not count, and needs a
   threshold: a correct service at its limit also has its page cache reclaimed and may read some of it
   again, and how much is unmeasured.

## Decision

We report a step that misses a time bound, while a service thrashed at its memory limit during it, as a
`resource` violation: the service needs more memory than its limit, and its slowness is the symptom.
The guest agent decides that the service thrashed during a step when, since the step before, its cgroup
reached its limit (the `max` count of `memory.events` grew) and file pages evicted from it were read
again (`workingset_refault_file` of `memory.stat` grew). Only a time violation is replaced; a wrong
response or effect is reported as before, and a service that was killed is reported as killed, as
ADR 0030 says.

The violation says that the service thrashed at its limit during the action, and what it then missed.

## Consequences

- A memory bug is reported as one on a slow host too, with the same kind as on a fast one, so shrinking
  keeps the cases that fail by thrashing.
- A correct service that thrashes at its limit and misses a bound is reported as needing more memory,
  which it does: its limit leaves no room for its own code.
- A service that thrashes but meets every bound passes, as under ADR 0030, where the page cache the kernel
  reclaims at the limit does not count and only a kill is a `resource` violation. Thrashing is reported
  only as the cause of a missed time bound. Whether it should be a violation on its own (option 5) is an
  open question.
- A request with no bound of its own may take 5 s (ADR 0030); one that thrashes past that is a
  `resource` violation too.
- Each step already asks the agent about memory; the answer gains whether the service thrashed.
