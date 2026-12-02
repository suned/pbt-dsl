# 0071. Load a restored Firecracker VM's memory before it runs

- **Status:** Accepted
- **Date:** 2026-12-02
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0030](0030-resources-in-the-dsl.md), [0069](0069-run-firecracker-unprivileged-in-namespaces-of-the-vm-driver.md),
  [0070](0070-run-ci-on-github-s-x86-64-linux-runners-a-job-for-each-corpus-entry.md),
  open question "How noisy time is in a VM"

## Context

Restored with its `File` memory backend, Firecracker maps the snapshot's memory file privately and lets
the kernel load it a page at a time as the guest touches it. The guest's first write to each page then
copies it. A service handling its first requests after a restore touches thousands of pages, so those
requests are slower than any later one, inside the time a specification bounds (ADR 0030). On CI
(ADR 0070), `canvases`, `rooms` and `notices` failed their correct services on first requests over a
50 or 100 ms bound. Virtualization.framework loads all of a VM's memory while it restores, so macOS does
not show this.

Measured on CI, per 256 MiB restore: touching every page from the driver with `process_vm_readv` before
the guest runs did not help, since writes still copy; writing every page with `process_vm_writev` fixed
`rooms`, but cost 370 to 440 ms, one fault per page.

## Options considered

1. **Keep the `File` backend and widen bounds or skip timing tests on Linux.** Hides real slowness in
   the service under test, and makes Linux test something different from macOS.
2. **Prefault from the driver** (above). Too slow, and touches another process's memory.
3. **The `Uffd` backend, with the driver copying all memory before the guest runs.** Firecracker gives
   the guest empty anonymous memory registered with a userfaultfd and sends the userfaultfd to the
   driver, which fills it with `UFFDIO_COPY`, 2 MiB at a time.

## Decision

We restore with the `Uffd` backend. On `restore`, the driver listens on a socket in Firecracker's
directory, copies the whole memory file into the guest, and answers `ok restore` only once the copy is
done. A thread of the driver then keeps answering the userfaultfd, a page at a time, for any page the
copy missed. If the copy fails, the driver kills Firecracker, which would otherwise wait for a missing
page forever, and `restore` fails.

## Consequences

- A restored guest's memory is its own and writable, so its first requests are as fast as later ones, as
  on macOS. The cost moves into `restore`, outside any bounded time: 100 to 200 ms for 512 MiB in the
  Lima VM (ADR 0068). Restore to the first answer took about as long as before there.
- The host needs read and write access to `/dev/userfaultfd`, which Ubuntu gives only to root. CI and the
  Lima VM open it to every user, as they do `/dev/kvm`.
- Each VM holds all of its memory. With the `File` backend, VMs restored from one snapshot shared the
  pages they had not written.
- Firecracker writes every byte of the memory file, so there are no holes to skip. Skipping pages that
  are all zeros, or restoring huge pages, which Firecracker supports only through `Uffd`, are possible
  later.
