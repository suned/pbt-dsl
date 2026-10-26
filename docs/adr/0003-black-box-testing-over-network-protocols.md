# 0003. Test the SUT as a black box over network protocols, inside a controlled environment

- **Status:** Accepted
- **Date:** 2026-10-26
- **Deciders:** project owner
- **Related:** [README: Architecture](../../README.md#architecture)

## Context

PBT frameworks usually call the code under test in-process, in the same language. That ties the
specification to one implementation language. It also cannot see effects outside the function call, such as
files written, hosts contacted, time spent or memory used. Those effects are part of what this project wants
to specify.

## Options considered

1. **In-process testing through language bindings.** Fast and precise, but needs one binding per SUT
   language. It cannot observe or control OS-level effects.
2. **Black-box over the network, SUT run as an ordinary process.** Language-independent. Cannot observe or
   control effects, and cannot reset state reliably.
3. **Black-box over the network, SUT run inside an environment the framework controls.** Language-independent.
   Makes effects observable and the environment (clock, dependencies, resources) controllable. Costs:
   slower test cases, and real engineering in the virtualization layer.

## Decision

We will treat the SUT as a black box. The framework interacts with it only through a network protocol
(HTTP and GraphQL first) and runs it inside a virtualization layer the framework controls. The specification
refers to protocol-level operations and observable effects, never to the SUT's internals.

## Consequences

- One specification can verify any implementation of a service, whatever its language.
- Effects, resource use, the clock and external dependencies become first-class parts of a specification.
- Test cases are expensive, so generation, shrinking and state reset must be designed to use few
  executions.
- The choice of isolation mechanism is now a key open question. See
  [open questions](../open-questions.md).
