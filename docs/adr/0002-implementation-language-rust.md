# 0002. Implement the framework in Rust

- **Status:** Accepted
- **Date:** 2026-10-26
- **Deciders:** project owner
- **Related:** [open questions: DSL form, virtualization mechanism](../open-questions.md)

## Context

The framework has to supervise and isolate other processes and intercept their file and network activity.
It has to measure their time and memory precisely, and run many expensive test cases quickly. It also has to
host a PBT runtime and a DSL. The implementation language affects all of these. A wrong choice is expensive to
reverse once the components exist.

## Options considered

1. **Rust.** Direct access to OS interfaces (namespaces, cgroups, seccomp, ptrace, eBPF) and to VM tooling.
   Predictable performance with no GC pauses distorting resource measurements. A strong type system for the
   DSL's intermediate representation. Mature async networking (tokio, hyper). Downside: slower to iterate on,
   and an embedded DSL in Rust is heavier for users than one in a dynamic language.
2. **Python.** Hypothesis is the most mature PBT engine available, and users could write specifications
   quickly. Downside: weak at low-level process control, and slow for the orchestration loop.
3. **TypeScript.** Close to HTTP and GraphQL tooling, and good for an embedded DSL. Downside: weak at
   low-level OS control.
4. **Go.** Good at process and network control. Downside: a less expressive type system for a DSL and its
   intermediate representation.

## Decision

We will implement the framework in Rust.

## Consequences

- The virtualization layer, PBT runtime and protocol adapters are Rust.
- We will build or adapt our own PBT runtime instead of wrapping Hypothesis. Existing Rust crates
  (`proptest`, `quickcheck`) and Hypothesis's design are prior art. Whether to depend on
  one is a separate decision.
- Choosing Rust for the framework does not decide the user-facing DSL. The DSL could still be an external
  language parsed by Rust, a Rust embedded DSL, or bindings from another language. That remains an open
  question.
