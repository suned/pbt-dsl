# 0073. Run Firecracker unprivileged in namespaces of the VM driver

- **Status:** Accepted
- **Date:** 2026-12-01
- **Deciders:** project owner
- **Related:** [0007](0007-run-each-sut-in-a-microvm-behind-a-per-platform-vm-driver.md),
  [0072](0072-develop-and-test-on-linux-in-a-lima-vm-on-macos.md)

## Context

ADR 0007 puts everything platform-specific in the VM driver, `pbt-vmm`. The runner gives it a Unix
datagram socket for the guest's Ethernet frames and a Unix socket for vsock connections, and drives it with
`start`, `pause`, `resume`, `save`, `restore` and `stop`. The Linux driver runs Firecracker. Three things
about Firecracker do not fit that boundary directly:

- **The network device attaches only to a tap device.** Making a tap device needs `CAP_NET_ADMIN`, and
  the framework must not need root. The usual ways around that are a privileged helper, or a tap device
  made once by an administrator, which limits how many VMs can run at once.
- **A saved state names the files the VM had open:** its disks and its vsock socket. The runner gives every
  VM its own directory, and its own copy of the writable disk, so a state saved by one VM names paths that
  another VM does not have.
- **The guest's network device offloads checksums and segmentation to the host by default.** The guest
  would then send frames whose checksums are left to the host and TCP segments larger than the MTU.
  `pbt-net` expects neither, and Virtualization.framework's frame attachment produces neither.

## Options considered

For the network:

1. **A tap device per VM, made with root** by a setuid helper or a sudo rule. Privileged code, and a host
   setup step.
2. **Tap devices made in advance by an administrator.** No privilege at run time, but a fixed number of VMs
   and a host setup step.
3. **A user namespace and a network namespace per driver.** The driver is root in its own namespaces, so
   it can make a tap device there, with the same name in every VM. It reads and writes the guest's frames
   through a packet socket bound to that device. It needs unprivileged user namespaces, which Ubuntu
   restricts by default.

For the paths in a saved state:

1. **A mount namespace** with every VM's files mounted at the same paths.
2. **Relative paths**, with Firecracker started in a directory of the VM's own that holds its vsock socket
   and links to its disks.
3. **Rewriting the paths** after a restore. Firecracker can override some of them, not all.

## Decision

We will use namespaces for the network and relative paths for saved states.

- The driver enters a new user namespace, mapped to the calling user, and a new network namespace. It makes
  the tap device `tap0` there, turns IPv6 off so that the namespace's kernel sends nothing of its own
  accord, and binds a packet socket to `tap0` that ignores the frames it sends itself. Two threads pass
  frames between the packet socket and the runner's datagram socket. Firecracker runs in the same
  namespaces and attaches to `tap0`.
- Firecracker runs in `<vsock>.fc/`. Its vsock socket is `v.sock` there, and its disks are links named
  `disk0`, `disk1`, … and `rw_disk`, all given to it by those relative names.
- The driver serves the same vsock protocol as the macOS driver, by translating `connect <port>` into
  Firecracker's `CONNECT <port>`.
- The driver adds `virtio_net.csum=0 virtio_net.gso=0` to the kernel command line, so that the guest
  sends only complete, checksummed frames, and adds its console (`ttyS0`). The runner no longer puts a
  console on the command line. Each driver adds its own.
- `save <path>` writes the machine state to `<path>` and the guest's memory to `<path>.mem`. A restore maps
  the memory file instead of reading it.
- The runner copies the writable disk for each restored VM. On Linux it clones the file where the file
  system can, and otherwise copies only its data, so that the copy of the sparse 1 GiB disk stays small.

## Consequences

- No part of the framework needs root. The host needs `/dev/kvm` to be accessible, and unprivileged user
  namespaces. On Ubuntu 23.10 and later that means turning off
  `kernel.apparmor_restrict_unprivileged_userns`. The Lima VM does both (ADR 0072), and a CI runner must
  too.
- Any number of VMs can run at once. Each has its own namespace, and its tap device disappears with it.
- A full snapshot holds all of the guest's memory, 512 MiB for the test VMs, against 16.5 MiB on macOS.
  Saving is slower, and saved states take more disk space. Firecracker's smaller snapshot kinds are not
  used, because the macOS driver has nothing like them (ADR 0007).
- The guest computes its own checksums and segments, which costs a little CPU in the guest.
