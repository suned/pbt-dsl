# 0014. Command-line interface

- **Status:** Accepted
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md), [0011](0011-form-of-the-dsl-and-its-model-language.md),
  [0012](0012-syntax-of-the-dsl-version-1.md), [0013](0013-run-configuration.md),
  [open questions: reporting](../open-questions.md#reporting)

## Context

The command line is the second user-facing surface, after the language. A developer runs it, but more
often a coding agent does: it writes a specification, checks it, runs it, reads the result and acts on it,
in a loop and without a human watching. So the interface has to be predictable for a program as well as
pleasant for a person: stable commands, exit codes that mean one thing each, and output that separates the
result from the progress around it.

Today there is a development binary, `pbt`, with `check` and `fmt`. ADR 0013 decided what a run needs
from the command line (`--cases`, `--max-steps`, `--seed`, `--no-isolation`, `--free-ports`). This record
decides the shape around them.

## Options considered

1. **Structure.**
   - (a) **One binary with subcommands** (`pbt check`, `pbt fmt`, `pbt run`), as `cargo` and `git` do.
     One thing to install and to learn, and room for later commands (`replay`, `init`).
   - (b) Separate binaries per task. Nothing is gained, and each needs installing.
   - (c) A single command whose flags select the task. Hard to read and hard to extend.
2. **What a failed run means to a program.** (a) **Distinct exit codes** for "the service violated its
   specification", "the specification is wrong" and "the service could not be run", or (b) one non-zero
   code and a message to parse. An agent needs to know which of the three to fix: the service, the
   specification or the setup. Parsing messages is fragile.
3. **Where output goes.** (a) **The result on standard output, progress and diagnostics on standard
   error**, so the result can be piped or captured on its own, or (b) everything on one stream.
4. **Argument parsing.** (a) **`clap`**, the standard Rust crate: help text, error messages for mistyped
   flags and shell completion come with it. (b) Hand-written parsing, which is what `pbt check` and
   `pbt fmt` use today. It works for two commands, but each new flag repeats work `clap` already does well.

## Decision

One binary, **`pbt`**, with subcommands (1a), distinct exit codes (2a), results on standard output and
everything else on standard error (3a), parsed with `clap` (4a). It lives in a crate of its own,
`crates/pbt`, so that the language crate (`pbt-dsl`) does not depend on virtual machines and images.

### Commands

| Command | What it does |
|---|---|
| `pbt check <spec>…` | Parses and checks specifications. Starts nothing. |
| `pbt fmt [--check] <spec>…` | Rewrites specifications in canonical layout, or with `--check` lists those that are not. |
| `pbt run <spec> [options]` | Checks the specification, starts its service (ADR 0013), runs the tests and reports the result. |

`pbt run` takes the options decided in ADR 0013: `--cases`, `--max-steps`, `--seed`, `--no-isolation` and
`--free-ports`. It runs one specification at a time.

Every command also takes `--help`. A mistyped command or flag is an error with a suggestion, as `clap`
gives.

### Exit codes

| Code | Meaning | What to fix |
|---|---|---|
| `0` | Success: the specification holds for every test case run, or `check`/`fmt` found nothing | nothing |
| `1` | The service violated its specification | the service, or the specification if it is wrong about the service |
| `2` | The specification or the command line is wrong: a parse or check error, an unknown flag, `fmt --check` finding a file out of layout | the specification or the command |
| `3` | The service could not be tested: the image could not be fetched, the service did not become ready, a VM could not start | the setup |

A run that finds a violation which does not reproduce reliably (`Nondeterministic`, ADR 0008) exits with
`1` and says so: the service still did something its specification forbids.

### Output

- **Standard output** carries the result: for `run`, the verdict and, on failure, the report; for `check`,
  one line per file that is correct. Nothing else is written there, so the result can be captured on its
  own.
- **Standard error** carries progress (preparing the image, starting the service, test cases run, shrinking)
  and all diagnostics.
- Output is plain text without colour unless the stream is a terminal. Progress that redraws a line is
  shown only on a terminal; otherwise progress is a few plain lines.
- The run always prints its seed and the resolved image digest (ADR 0013), so that it can be repeated.
- What the failure report contains, and a machine-readable format (such as `--format json`), are decided
  in the failure-report decision. Until then the report is plain text: the failing action sequence after
  shrinking, and the expected and observed response fields of the failing step.

### Where the guest and the VM driver come from

`pbt run` needs the VM driver (`pbt-vmm`, signed on macOS) and the guest kernel and initrd (ADR 0007). For
now it finds them in the development locations (`target/debug/pbt-vmm`, `guest/out/`), or where the
environment variables `PBT_VMM` and `PBT_GUEST` point. How they ship to users who do not build the project
(bundled into the binary, or installed next to it) is decided with distribution.

## Consequences

- An agent can tell from the exit code alone whether to fix the service, the specification or the setup.
- `pbt check` and `pbt fmt` move from `pbt-dsl` to the new crate, and gain `--help` and proper errors.
- `clap` is the first dependency chosen for user-facing behaviour. Its error and help formats become part of
  what users see.
- The corpus acceptance tests can run through the same code path as `pbt run`, through a library function
  that the binary also calls, rather than by spawning the binary.
- Later commands (`replay` for a recorded failure, `init` for a new specification) fit as subcommands.
- Running several specifications in one invocation, and running only some actions, are left for later.
