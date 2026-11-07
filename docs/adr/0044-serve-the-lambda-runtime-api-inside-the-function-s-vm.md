# 0044. Serve the Lambda Runtime API inside the function's VM

- **Status:** Accepted
- **Date:** 2026-11-07
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0010](0010-package-suts-as-oci-images.md), [0020](0020-time-in-the-dsl.md),
  [0021](0021-effects-in-the-dsl.md), [0041](0041-run-several-services-together.md),
  [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md),
  [open questions: Lambda functions in a VM](../open-questions.md#virtualization-layer)

## Context

[ADR 0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md) runs AWS Lambda functions by serving
the Runtime API to the function's own program. Its last step puts functions in VMs, as every other service
runs, and it says how: "In a VM, the Runtime API is reached at an address the VM's network passes to the
host, as an imitation's is." It also says that the saved state, in a VM, is the initialised environment.

The two do not fit together. A VM is saved once its service is ready and restored for every test case
(ADR 0007). A function is ready when its program, initialised, first asks for an invocation: it waits in
`GET …/invocation/next`, on an open connection. If the Runtime API is on the host, that connection is saved
with the guest while its other end, and the VM network's state for it, belong to the run that saved it.
After a restore the guest waits on a connection nobody holds. The program never hears of an invocation;
a runtime that notices the connection is dead treats a failed `/next` as fatal and exits, as
`aws-lambda-go` does.

The open question on Lambda functions in a VM lists three ways out: save before the program first
connects, so that every test case pays for its initialisation, which saving was for; carry the
connection's state across the restore in the VM's network; or reset the connection and rely on runtimes
that retry, which not all do. It also asks what a new execution environment is in a VM, which on the host
is a new process.

On Lambda itself the Runtime API is served inside the execution environment's sandbox, by a process the
platform runs beside the function, not across a network.

## Options considered

### Where the Runtime API is served

1. **On the host**, reached through the VM's network, as ADR 0043 says, with one of the open question's
   three remedies. Each costs what it says: initialisation in every test case, a TCP stack whose state is
   saved and restored beside the guest's, or runtimes the framework cannot run.
2. **Inside the guest, by the guest agent**, on the guest's loopback interface. The program's `/next`
   connection then has both ends in the guest, is saved with it and is whole after a restore. The host asks
   the agent for an invocation over vsock, as it asks it for everything else, after the restore, on a new
   connection. As on Lambda, the API is local to the environment.

### What a new environment is

1. **The agent stops the program and starts it again**, in the same VM, with `/tmp` emptied. The program
   initialises again, as every cold start of a function without SnapStart does; Lambda offers SnapStart
   for Java, Python and .NET only, and the functions this was built for are Go and Node. One message to
   the agent; the VM, its network, its clock and its record of effects stay.
2. **Restoring the function's saved VM again.** Memory and `/tmp` exactly as after initialisation, as
   SnapStart gives, but initialisation does not run again, and the VM is swapped in the middle of a test
   case: its network, its clock and the baseline for its effects must be carried over. It is faithful to
   SnapStart functions only, and costs a restore for each new environment.

## Decision

Options 2 and 1.

- **The guest agent serves the Runtime API** to the function's program, at `127.0.0.1:9001` in the guest
  (`AWS_LAMBDA_RUNTIME_API`), with what ADR 0043 says of it: its paths, readiness at the first `/next`,
  an initialisation error, and 501 for extensions. The host-side and guest-side servers are one
  implementation, in a crate both build.
- **Readiness and saving.** The VM is saved when the program first waits in `/next`, with that request
  held by the agent. Restoring it gives an initialised environment whose request is still waiting, which is
  what ADR 0043's "the saved state is the initialised environment" asks for.
- **An invocation** is a request from the host to the agent over vsock with the payload and the
  function's timeout. The agent answers the held `/next` with it, its request id and a deadline
  `Lambda-Runtime-Deadline-Ms` from the guest's own clock, which is the specification's clock
  (ADR 0020), and replies with what the program posts. The timeout is still measured on the host (ADR
  0043).
- **A new environment**, whether chosen or after a timeout, is the agent stopping the program, emptying
  `/tmp`, and starting the program again, which initialises again; the invocation that follows waits for
  its first `/next`. A program that fails to initialise then fails that invocation, as on Lambda.
- **Everything else is ADR 0043's.** The function URL's gateway and the event sources' pollers stay on
  the host, and call the function through the agent. Another service reaches a function URL at the
  function's name, as it reaches a port (ADR 0041), and the host passes the connection to the gateway.
- **Compiled functions.** A function in a VM runs a Linux build. Naming a Linux build and a host build
  of one function stays with the open question on packaging; until it is decided, the corpus builds a
  copy of an entry for Linux to test it in VMs, and the specification does not change.

This amends ADR 0043's sentence on where the Runtime API is reached in a VM, and settles the open question
on Lambda functions in a VM.

### Order of work

1. ADR 0041's second step, several services in VMs, which this needs first.
2. The Runtime API in its own crate; the agent serves it, invokes and starts new environments; functions
   in VMs, with `referrals` tested in VMs on its correct variant and `counter-ids`.

## Consequences

- A function in a VM is restored initialised, so a test case does not pay for initialisation unless it
  chooses a new environment, and any runtime works, whatever it does when `/next` fails.
- The guest agent grows a small HTTP server, and the framework's protocol with it grows by an invocation
  and a new environment. The host and guest share the Runtime API's code, so the two cannot drift.
- A new environment in a VM costs the program's initialisation, as on the host and as on Lambda without
  SnapStart. Functions that use SnapStart are tested as if they did not; saving after initialisation for
  those, by restoring, is left until one is wanted.
- What the program writes to `/tmp` is an effect, as any file is (ADR 0021), and emptying it for a new
  environment is not one.
- Testing an entry with compiled functions in VMs needs a Linux build beside the host build, which the
  open question on packaging keeps.
