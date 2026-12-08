# 0079. Show each service's output for the shrunk case, step by step

- **Status:** Accepted
- **Date:** 2026-12-08
- **Deciders:** project owner
- **Related:** [0008](0008-write-the-pbt-runtime-with-choice-sequence-shrinking.md),
  [0014](0014-command-line-interface.md), [0036](0036-check-events-after-their-action-while-later-actions-run.md),
  [0041](0041-run-several-services-together.md), [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [0045](0045-run-infrastructure-from-its-own-image-beside-the-services.md),
  [0046](0046-draw-the-system-a-specification-describes-as-an-interactive-page.md),
  [0063](0063-run-several-specifications-together.md); open questions "Logs of the services", "Failure
  output", "Stepping through a test case"

## Context

A failure report shows the shrunk case's steps and the one check that failed: what was expected and what
was observed. That is enough while one service answers one request. It is not enough when several services
and infrastructure take part, and the failure is seen far from its cause.

A specification of a real system showed this. A function could not reach its tables, and the report said
only that it did not delete a message from its queue. Whatever the function logged, the report did not
show, so the cause was found by reading its code. Its log would have named the cause in one line.

Today the framework keeps what a service writes, and then throws it away:

- The guest's agent keeps the last 64 KB of a service's standard output and standard error, merged, and
  shows them only when the service fails to start. The same holds for a function's program.
- A setup run on the host writes to a file that is shown only when the setup fails.
- A service's VM is saved once it is ready, and every test case restores it, so what the service wrote
  while starting is in the agent's memory at the start of every test case.

What a service writes is usually not deterministic in its details: times, request identifiers and
addresses differ from run to run. So output cannot be part of a check, only of the report.

## Options considered

1. **Which run's output is shown.**
   - (a) Every test case's, kept until the run ends. Costs a read from every VM at every step of
     thousands of test cases, for output of which only the last case is shown.
   - (b) **A replay of the reported case.** Confirmation already replays the shrunk case (ADR 0008), so
     recording output in those replays costs nothing more than the reads. It is a replay, not the case
     that failed first, so a nondeterministic failure may show output from a replay that failed
     differently. Shown only from a replay that failed the same way, this cannot happen.
   - (c) One more replay after confirming, only for the output. A test case's time more, and no better
     than (b).
2. **Whose output.**
   - (a) The service under test only.
   - (b) **Every process the framework starts for a test case**: each service (ADR 0041), each function
     (ADR 0043), each dependency run from its own image (ADR 0045), and each service of another
     specification run with it (ADR 0063), in a VM or, with `--no-isolation`, on the host. Imitations
     write nothing: what they receive and answer is already the report's. A cause can be in any of these,
     as a table the dependency refused to create.
3. **Output written while starting.** It is written once, before the save, and is in every test case.
   - (a) Left out. A warning while starting, such as a setting it could not read, is often the cause.
   - (b) **Shown once, before the first step**, as `while starting`.
4. **How output is tied to steps.**
   - (a) One block per process after the steps. Leaves the reader to match lines to steps.
   - (b) **Under each step, what each process wrote while that step ran**: from the step's start to the
     next step's start. The runner asks each process's agent for its new output at every step boundary
     of the replay. A step's events heard while later steps run (ADR 0036) and deliveries made on their
     own write while some step runs, and their output shows under that step; a line under step 3 says
     only when it was written, not what caused it.
   - (c) A time on every line. The guest's clock starts every test case at a fixed instant and moves
     only between steps (ADR 0020), so its times cannot order lines within a step. The host's arrival
     times need a stamp on every chunk, for no more than (b) shows.
5. **How much is shown.** A service with verbose logging can write thousands of lines in a step.
   - (a) All of it, in the report. The check that failed scrolls off the screen.
   - (b) **The last 20 lines of each process at each step, in the report, with how many were left out;
     all of it in a file**, its path given below the report. The lines nearest the failure are usually
     the last a step wrote.
   - (c) Only a file. The report would not show the one line that names the cause.
6. **When it is shown.**
   - (a) **After a failure that ran a service**: a violation, a failure that did not reproduce reliably,
     and a case that could not be tested with the imitations. Not after a mistake in the specification
     found in the model, nor after a run that passes.
   - (b) Also on request after a run that passes. Nothing failed to explain, and the cases differ.

## Decision

1b, 2b, 3b, 4b, 5b and 6a.

After a failure, the report shows, under each step of the shrunk case, what each process wrote while it
ran. For the example above, with names and lines made up, it would read like this:

```text
api, link, link_events, core: effect violation in `deliver_milestone`, found after 61 test cases
  Shrunk to 3 actions:
  while starting
     link_events │ INFO  connected to sqs at http://sqs:9324
  1. share collection "c1"
  2. sign_up from link 1
     link_events │ ERROR ResourceNotFoundException: Requested resource not found (table: link-events)
     link_events │ WARN  leaving message 7d1e… on the queue
  3. deliver_milestone kind "kyc"
         expected: message 7d1e… deleted from `link-events-queue`
         observed: still on the queue
  seed 18 · in VMs · shrunk in 212 attempts
  All of each service's output: /tmp/pbt-output-api-18/
```

### Rules

- **Output is recorded in the confirmation replays** of the reported case, and shown from the first that
  failed the same way. The cases run before it, and shrinking's attempts, are not recorded.
- **A process's output** is what it writes to standard output and standard error, merged in the order the
  agent reads them. Each line is shown with the name the specification gives the process: a service's,
  a dependency's, or `<specification>: <service>` for another specification's.
- **A step's output** is what each process wrote from the step's start to the next step's start, or for
  the last step until its check failed. It is shown under the step, process by process, in the order the
  specification declares them. A step during which nothing was written shows none.
- **Output written before the save** is shown once, under `while starting`, before the first step. A
  function that starts a new execution environment (ADR 0043) writes its new start-up under the step that
  started it.
- **At most the last 20 lines** of each process at each step are shown, after a line saying how many
  were left out. All of each process's output, its lines marked with their step, is written to a file
  per process in a new directory under the system's temporary directory, named after the specification
  and the seed. Its path is the report's last line.
- **Output never changes a result**: it is not checked, and a run's exit status is unchanged (ADR 0014).

## Consequences

- A failure whose cause a service logged is explained in the report, without reading the service's code
  or adding logging and running again.
- The agent keeps each process's output since it was last asked, not only a tail for start-up failures,
  and answers a request for it. The runner asks at every step boundary, only while confirming. The 64 KB
  the agent keeps at most applies to each step, so a step that writes more loses its earliest output, and
  the report says so.
- Confirmation replays take a request to every VM at every step more; a shrunk case has few steps.
- The directory of output files is the first file a run writes besides its report. Where failure artifacts
  go, and a machine-readable form, stay with the open question "Failure output".
- Stepping through a test case (ADR 0046's open question) can show the same recording at each step.
- The open question "Logs of the services" is settled.
