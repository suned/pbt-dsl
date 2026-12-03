# 0076. Restore the next test cases' VMs while one runs

- **Status:** Accepted
- **Date:** 2026-12-02
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0041](0041-run-several-services-together.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [0067](0067-answer-a-request-open-at-the-save-once-the-vm-is-restored.md),
  [0071](0071-give-a-pass-that-keeps-failing-way-to-the-next.md),
  [0075](0075-load-a-restored-firecracker-vms-memory-before-it-runs.md)

## Context

A service in a VM is started once, saved, and restored before every test case (ADR 0007, 0041, 0045). The
VM's network forwards what the service sends to its dependencies to that test case's own imitations and
relays, which listen on ports of their own, so a VM is restored once a test case's dependencies listen.

Measured over the corpus's VM suite, fifteen entries and 32,888 test cases, with `PBT_TIMINGS`:

| Phase | Share of test-case time |
|---|---|
| Setting a test case up, nearly all restoring its VMs | 74% |
| Its steps | 24% |
| Of the steps, the imitations' quiet period | 4% |
| Of the steps, waiting out the specifications' time bounds | 6% |
| Of the steps, the requests | 5% |

A test case took 334 ms on average. A restore is a driver process started, 35 ms, and the framework's
restore of the saved state, 140 to 320 ms; several VMs restored at once slow each other.

How a restore's time depends on the guest's memory, measured with a Go server saved and restored fifteen
times (`crates/pbt-vm/tests/restore_memory.rs`):

| Memory | Saved state | One restore | Three at once |
|---|---|---|---|
| 128 MiB | 14 MiB | 110 ms | 154 ms |
| 256 MiB | 15 MiB | 121 ms | 164 ms |
| 512 MiB | 17 MiB | 143 ms | 284 ms |
| 1,024 MiB | 20 MiB | 201 ms | 373 ms |

A guest is given 256 MiB or more. Less memory saves little, and even the smallest guest pays 110 ms, but
three restores at once cost little more than one.

## Options considered

1. **Shorten the waits within a step.** A signal that the service is idle in place of the quiet period
   saves at most the 4% the quiet period takes.
2. **Give guests less memory.** 11 ms a restore from 256 to 128 MiB, and many services need more.
3. **Restore the next test cases' VMs while one runs.** Every test case restores the same saved states. A
   VM can be restored and left paused, its network forwarding nowhere, and resumed when its test case
   starts with that test case's endpoints: the guest runs nothing while paused, so it starts from the
   saved state as it does now. Resuming takes under a millisecond.
4. **Reset a VM's state between test cases instead of restoring it.** Not pursued: a reset depends on the
   service's state being resettable from outside, and was judged not worth it.

## Decision

Option 3. Before a test case's VMs are needed, they have already been restored, paused, on a thread of
their own; the test case resumes them with its endpoints and takes over the connections held at the save
(ADR 0067), and a restore for a later test case starts. The network of a paused VM serves no endpoint, and
is given its test case's when the VM resumes.

Three test cases ahead are restored, for every specification. At most a quarter of the cores' worth of VMs
restore at once across the process: a restore ahead of its test case waits while that many are being
restored, and goes ahead at once when its test case starts. `PBT_RESTORE_AHEAD` sets how many test cases
ahead, 0 to restore each as it starts, and `PBT_RESTORE_LIMIT` how many VMs at once.

This is taken although two of `canvases`' tests then fail on their 50 ms bounds: time bounds are flaky
under load with or without restoring ahead, and are to be revisited as a whole (open question "How noisy
time is in a VM").

### Measured

Five entries, `kv-store`, `sessions`, `accounts`, `deposits` and `referrals`, 3,967 test cases, three tests
at a time as the VM suite runs them, at a load of 10 to 18 from other work:

| Test cases restored ahead | Mean test case | Mean set-up | Mean step | Wall time, summed |
|---|---|---|---|---|
| None, as before | 206 ms | 169 ms | 6.9 ms | 545 s |
| One | 185 ms | 142 ms | 7.9 ms | 489 s |
| Two | 130 ms | 75 ms | 10.1 ms | 366 s |
| Three | 122 ms | 55 ms | 12.3 ms | 359 s |

Every test passed at every depth. One ahead hides only as much of a restore as the test case's steps
take, 35 ms in these entries; two keep two restores in flight. Restoring ahead makes steps slower, as the
restores take the cores the services run on, and restores are retried more often, 22 times rather than
none at one ahead and 41 at three, as the framework refuses a restore when memory is short.

`canvases`, whose rules bound responses to 50 ms, and `loyalty`, with three VMs a test case and
imitations, none ahead and then two ahead, at a load of 11 to 19 that other work on the machine shared:

| | None ahead | Two ahead |
|---|---|---|
| `canvases`: set-up's share of a test case | 70% | 19% |
| `canvases`: its tests | 8 of 8 pass | 5 of 8 pass |
| `loyalty`: wall time | 746 s | 833 s |
| `loyalty`: test-case time, summed | 1,991 s | 2,284 s |

In `canvases`, three tests fail with responses over their bound: the bug `backtracking-name` is found but
does not reproduce, `slow-fill` shrinks to five steps rather than two, and the correct service fails. The
same three failed with none ahead in a run of the whole suite at a load of 10, so the bound is sensitive
to load whatever the cause; restores ahead are one more cause. In `loyalty`, two test cases ahead are six
VMs restoring beside the three running, and the run is slower than restoring none ahead.

By entry, the mean test case in the five-entry runs above, and `loyalty` again with one ahead in a run
that started at a load of 5:

| Entry | VMs a test case | None ahead | One | Two | Three |
|---|---|---|---|---|---|
| `kv-store` | 1 | 161 ms | 157 ms | 91 ms | 71 ms |
| `deposits` | 1 | 193 ms | 165 ms | 98 ms | 76 ms |
| `referrals` | 4 | 367 ms | 303 ms | 298 ms | 348 ms |
| `loyalty` | 3 | 420 ms | 549 ms | | |

With one ahead, `loyalty`'s wall time rose from 830 s to 1,049 s and a restore from 270 ms to 439 ms. The
number of VMs a test case has does not decide whether restoring ahead pays, since `referrals` gains with
four and `loyalty` loses with three; how many restores run at once across the tests running together, and
on how many free cores, does.

A limit on the VMs restored at once across the process, `PBT_RESTORE_LIMIT`, by default a quarter of the
cores, three on the machine measured: a restore ahead of its test case waits while that many are being
restored, and goes ahead at once when its test case starts. Three test cases ahead under the limit, each
pair run back to back:

| | None ahead | Three ahead, limited |
|---|---|---|
| Five entries above: wall time | 547 s | 376 s |
| `loyalty`: wall time | 667 s | 673 s |
| `canvases`: wall time | 276 s | 173 s |
| `canvases`: mean step | 58 ms | 80 ms |
| Tests passing | 20 of 20 | 18 of 20 |

The limit makes `loyalty` neither faster nor slower, where unlimited it was 25% slower. In `canvases`,
`backtracking-name` is found but does not reproduce and `slow-fill` shrinks to three steps rather than
two, both from responses over their 50 ms bound while restores run beside the steps.

## Consequences

- A test case no longer waits for its VMs to be restored unless the restores ahead of it have not
  finished.
- Restores ahead compete with the running test case for cores and memory, so its steps run slower; a rule
  that bounds a response tightly sees that.
- When a run ends, the VMs restored ahead are restored for nothing.
- `canvases`' tests of its time bounds fail more often until time bounds are revisited.
- The measurements were taken while other work loaded the machine; the default depth and limit may want
  tuning on an idle one.
