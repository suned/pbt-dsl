//! `pbt-vmm`: the VM driver for macOS (ADR 0007). It runs one Linux VM with Virtualization.framework.
//!
//! It must be signed with the `com.apple.security.virtualization` entitlement (`devbox run build-vmm`).
//! See `vz.rs` for its arguments and its control protocol.

#[cfg(target_os = "macos")]
mod vz;

#[cfg(target_os = "macos")]
fn main() {
    vz::main();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("pbt-vmm runs only on macOS");
    std::process::exit(2);
}
