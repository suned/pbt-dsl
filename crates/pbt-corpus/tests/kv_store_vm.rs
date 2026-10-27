//! Acceptance test for `corpus/kv-store` with every test case in a microVM (ADR 0007, 0010). The service
//! runs in its OCI image (`image` in `expected.json`) with the entry's files at `/sut`. Each variant is
//! booted and started once, then saved; every test case restores that saved state.
//!
//! macOS only, and ignored by default because it needs the signed VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(target_os = "macos")]

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use pbt_corpus::expected::{Manifest, entry_dir};
use pbt_image::{Image, Layer};
use pbt_runner::Sut;
use pbt_vm::{Start, Vm, VmConfig};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The kv-store image, prepared once for all tests in this process.
fn image(manifest: &Manifest) -> &'static Image {
    static IMAGE: OnceLock<Image> = OnceLock::new();
    IMAGE.get_or_init(|| {
        let reference = manifest.image.as_deref().expect("kv-store names an image");
        let entry = Layer {
            dir: entry_dir("kv-store"),
            prefix: "sut".into(),
        };
        pbt_image::prepare(
            reference,
            "linux/arm64",
            &[entry],
            &repo().join("target/images"),
        )
        .unwrap_or_else(|e| panic!("prepare {reference}: {e}"))
    })
}

/// Saves a VM with `variant` started, and returns a factory that restores it for every test case.
fn vm(manifest: &Manifest, variant: &str) -> Box<dyn FnMut() -> Box<dyn Sut>> {
    let image = image(manifest);
    let dir = repo().join("target/vm-corpus");
    std::fs::create_dir_all(&dir).expect("create target/vm-corpus");
    let config = VmConfig {
        vmm: repo().join("target/debug/pbt-vmm"),
        kernel: repo().join("guest/out/Image"),
        initrd: repo().join("guest/out/initrd.cpio.gz"),
        cpus: 1,
        memory_mib: 256,
        machine_id: dir.join(format!("kv-store-{variant}.machine-id")),
        disks: image.layers.clone(),
    };
    let start = Start {
        argv: manifest.argv(variant),
        cwd: Some("/sut".into()),
        env: image.env.clone(),
    };
    let state = dir.join(format!("kv-store-{variant}.vzstate"));
    let t = Instant::now();
    Vm::snapshot(&config, &start, &state).unwrap_or_else(|e| panic!("[{variant}] snapshot: {e}"));
    let size = std::fs::metadata(&state).map(|m| m.len()).unwrap_or(0) as f64 / (1 << 20) as f64;
    println!("[{variant}] snapshot in {:?} ({size:.1} MiB)", t.elapsed());

    let restores = Arc::new(AtomicUsize::new(0));
    let started = Instant::now();
    let variant = variant.to_string();
    Box::new(move || {
        let n = restores.fetch_add(1, Ordering::SeqCst) + 1;
        if n.is_multiple_of(100) {
            println!(
                "[{variant}] {n} restores, {:?} per test case",
                started.elapsed() / n as u32
            );
        }
        let vm = Vm::restore(&config, &state, Vec::new())
            .unwrap_or_else(|e| panic!("restore {}: {e}", state.display()));
        Box::new(vm)
    })
}

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn delete_noop() {
    common::assert_caught(&vm, "delete-noop", 300);
}

#[test]
#[ignore]
fn empty_value_crash() {
    common::assert_caught(&vm, "empty-value-crash", 300);
}

#[test]
#[ignore]
fn size_overcount() {
    common::assert_caught(&vm, "size-overcount", 300);
}

#[test]
#[ignore]
fn stale_overwrite() {
    common::assert_caught(&vm, "stale-overwrite", 300);
}
