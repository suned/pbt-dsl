//! `pbt-vmm`: the VM driver (ADR 0007). It runs one Linux VM: with Virtualization.framework on macOS
//! (`vz.rs`), and with Firecracker on Linux (`firecracker.rs`, ADR 0073).
//!
//! On macOS it must be signed with the `com.apple.security.virtualization` entitlement
//! (`devbox run build-vmm`).
//!
//! Arguments:
//!
//! ```text
//! pbt-vmm --kernel PATH --initrd PATH --cmdline TEXT --cpus N --memory-mib N
//!         --machine-id PATH --console PATH --net PATH --vsock PATH [--disk PATH]... [--rw-disk PATH]
//! ```
//!
//! - `--cmdline`: the kernel command line. The driver adds the console its VM has.
//! - `--disk`: a disk image attached read-only as a virtio block device, in order (`/dev/vda`, `/dev/vdb`, …).
//! - `--rw-disk`: a disk image attached writable, after the read-only ones.
//! - `--machine-id`: a file for the VM's identity, where the platform needs one.
//! - `--console`: a file that receives the guest's console output.
//! - `--net`: a Unix datagram socket bound by the framework. The VM's network device sends each Ethernet
//!   frame there as one datagram, from a socket bound at `<net>.vmm`; datagrams sent to `<net>.vmm` reach
//!   the guest.
//! - `--vsock`: a Unix stream socket this process listens on. A client sends `connect <port>\n`, gets back
//!   `ok\n` or `error <reason>\n`, and is then spliced to that vsock port in the guest.
//!
//! The driver prints `save_restore supported` (or `save_restore unsupported <reason>`), then `ready`.
//! Control: one command per line on stdin, answered on stdout with `ok <command>` or
//! `error <command> <reason>`. Commands: `start`, `pause`, `resume`, `save <path>`, `restore <path>`
//! (only before `start`; the VM is paused afterwards) and `stop`. `save <path>` may also write `<path>.mem`.
//! The process exits when stdin closes.

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod args;
#[cfg(target_os = "linux")]
mod firecracker;
#[cfg(target_os = "linux")]
mod uffd;
#[cfg(target_os = "macos")]
mod vz;

#[cfg(target_os = "macos")]
fn main() {
    vz::main();
}

#[cfg(target_os = "linux")]
fn main() {
    firecracker::main();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("pbt-vmm runs only on macOS and Linux");
    std::process::exit(2);
}
