# 0013. Run configuration

- **Status:** Accepted; amended by [0043](0043-run-every-service-on-a-platform-and-add-aws-lambda.md) (every `service` block names its platform, and its `port` lines are
  resources of `platform server`)
- **Date:** 2026-10-27
- **Deciders:** project owner
- **Related:** [0006](0006-layout-of-a-reference-corpus-entry.md), [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0010](0010-package-suts-as-oci-images.md), [0012](0012-syntax-of-the-dsl-version-1.md),
  [open questions: DSL](../open-questions.md#dsl)

## Context

To run a specification, the framework needs to know which image to start, how to start it, which port
number is behind each port name, when the service is ready, and how hard to test it (how many test cases,
which seed). Today only the corpus can run a specification, through conventions in `expected.json` that
users cannot be asked to follow: a `--port` argument, and a `listening on <port>` line on stdout.

ADR 0012 kept all of this out of the specification (its option 8), on the grounds that it is deployment
configuration rather than behaviour. On reflection that grouping is wrong. How the service is set up shapes
the behaviour being tested and is worth a reviewer's attention: a specification that passes against a
service started with `--disable-auth`, on the wrong port, or on a different runtime, says something
different. How hard a particular run tests is a different matter, and changes from run to run.

ADR 0012's two principles still hold:

- **The service decides its ports.** The framework does not choose port numbers or require the service to
  accept one.
- **The framework does not assume how the service is started.** The image's config supplies the defaults
  (ADR 0010), and the user can override them.

## Options considered

1. **A configuration file of its own** (`pbt.toml`), with flags overriding it. A format every agent knows,
   but a second file whose port names must match the specification's, a second parser and a second set of
   error messages, and the setup that shapes behaviour is out of the reviewer's sight.
2. **The service's setup in the specification, run options on the command line.** The `service` block
   says everything about what runs: image, command, ports, readiness. The command line says how hard to
   test: the number of test cases, the seed. One file, one format, and what the reviewer reads is what runs.
3. **As option 2, plus a `defaults` block of run options** (image, test budget) that the command line can
   override. More flexible, but it splits the service's setup across two blocks, and how the service is
   started becomes something a run can change. It can be added later if a need appears.

## Decision

Option 2. The **`service`** block holds the service's whole setup, and the command line holds the options
of a run. Nothing in the `service` block can be changed from the command line, so what the reviewer reads
there is what runs.

This revises option 8 of ADR 0012: the service's setup moves into the specification.

### `kv-store` as an example

```text
// An in-memory key-value store over HTTP.
service kv_store {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["python3", "server.py", "--port", "{api}"]
  port api = 8080
  ready_timeout = 10s
}

state store = empty map
…
```

```sh
pbt run kv-store.pbt
pbt run kv-store.pbt --cases 2000 --seed 42
```

### The `service` block

| Entry | Meaning | Default |
|---|---|---|
| `image = <string>` | the OCI image, by digest or by tag (below) | required |
| `layer <dir> at <path>` | a local directory added to the image, relative to the specification; repeatable | none |
| `command = [<string>, …]` | the full argument list, replacing the image's Entrypoint and Cmd | the image's |
| `workdir = <string>` | the working directory | the image's WorkingDir |
| `env <NAME> = <string>` | an environment variable, replacing one of the same name in the image's Env; repeatable | the image's Env |
| `port <name> = <number>` | the number the service listens on, for each port the actions use | required for each port |
| `ready_timeout = <duration>` | how long to wait for every port to accept a connection | `30s` |

- **Image references.** An image may be pinned by digest (`…@sha256:…`) or named by tag (`…:3.12-alpine`,
  `…:latest`). A tag is resolved to a digest once, at the start of each run, and the run uses that digest
  throughout: prepared layers and saved VMs are keyed by it, so a tag that has moved is never served from a
  stale snapshot. The run reports the resolved digest, and so does a failure report, so that a failure can
  be replayed against the same image after the tag has moved. A digest is the reproducible choice; a tag
  is the convenient one.
- Strings in `command` and `env` may refer to a port by name, as in `"{api}"`, which stands for its number.
  The framework adds no arguments or variables of its own.
- The service may listen on `127.0.0.1` or on all interfaces; the framework connects from inside the VM.
- **Readiness.** The service is ready when every declared port accepts a TCP connection. It needs nothing
  from the service. If that has not happened within `ready_timeout`, or the service exits first, the run
  stops with the service's output and no test case runs. Readiness is checked once: the VM is saved when the
  service is ready, and every test case starts from that saved state (ADR 0010).

### The command line

`pbt run <spec>` takes the options of a run:

| Flag | Meaning | Default |
|---|---|---|
| `--cases <n>` | test cases per run | `100` |
| `--max-steps <n>` | actions per test case | `20` |
| `--seed <n>` | the seed of the run | random, and reported |
| `--no-isolation` | run the service as a host process (below) | off |
| `--free-ports` | with `--no-isolation`, let the framework choose the port numbers | off |

### Without a VM

`--no-isolation` runs the service as a plain host process, for platforms without a VM driver yet (Linux,
until Firecracker exists) and for fast local iteration. It runs `command`, `workdir` and `env` on the host,
with the specification's directory as the base for a relative `workdir`, and ignores `image` and `layer`.
Effects and clock control are not available, and the report says so. Fixed ports clash when several
services run on one host, so `--free-ports` lets the framework choose a free port for each name. That only
works when `command` or `env` refer to the ports by name, as kv-store's `"{api}"` does, and the framework
reports an error otherwise.

### New syntax

- **Lists**: `[<expr>, …]`, used by `command`.
- **Durations**: a number followed by `ms`, `s` or `m`, such as `10s`.
- `=` keeps its meaning from ADR 0012: `port api = 8080` states that the port `api` is 8080.

### Corpus entries

The `service` block replaces `start` and `image` in `expected.json`, which keeps only the variants and their
expected outcomes. Each variant is selected by an argument the acceptance tests append to the
specification's command through the framework's API. That is test code standing in for a user who edits
the command, not a feature of the language. The framework no longer reads the `listening on <port>`
announcement. This amends ADR 0006 (where the start command lives) and ADR 0010 (where the image is named,
and that it may be a tag).

## Consequences

- A user can run a specification against their own service with an image and a `.pbt` file, without
  changing the service.
- The corpus exercises the same path users take, instead of conventions of its own.
- The checker knows the ports, so a port that an action uses but the service block does not number, or
  `"{apii}"` in a command, is an error before anything starts.
- How often `image` changes depends on how the service is packaged. With a stable base image and the
  service's own files added as a `layer`, as kv-store does, the digest changes only when the runtime is
  upgraded, which is worth reviewing. A service whose image is built for every change would need its
  specification edited for every build. Overriding the image from the command line (option 3, or a single
  `--image` flag) is the follow-up if that becomes a real need.
- Several services that interact, each with its own image, fit either as one specification per service or
  as several `service` blocks in one specification. Which one is decided with the open question on
  stateful dependencies.
- The VM runner changes: the agent forwards the declared port instead of the announced one, and waits for
  every port to accept connections before the VM is saved.
- Allowing tags relaxes ADR 0010, which required a digest. A run with a tag needs registry access to
  resolve it, and two runs of the same specification may test different images. The reported digest
  makes that visible.
- Developing against a local image is awkward: ADR 0010 reads images from a registry. Local images (an OCI
  layout directory, or a local daemon's images) are a follow-up. Until then, `layer` can add a locally
  built binary to a published base image.
- ADR 0012's status line records that its option 8 is revised here, and ADR 0006's and ADR 0010's status
  lines record the amendments above.
