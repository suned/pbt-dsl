//! The virtualization layer's own tests (ADR 0004): the virtualization probe (corpus/probe) performs
//! scripted actions in a real VM, and the effects the framework observes must match them. They cover the
//! four acceptance criteria of ADR 0007: clock control, file effects, outbound connections and mocks, and
//! boot and restore times.
//!
//! Ignored by default, because they need the VM driver and the guest image. Run them with
//! `devbox run test-virt` on macOS, and `devbox run linux test-virt` for Firecracker.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pbt_agent_proto::{Change, FileEffect, Reply, Request};
use pbt_net::{Mock, Outbound, Protocol};
use pbt_vm::{Vm, VmConfig};

const PROBES: [&str; 3] = ["/bin/probe-musl", "/bin/probe-glibc", "/bin/probe-go"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config(name: &str) -> VmConfig {
    let repo = repo();
    let ids = repo.join("target/virt");
    std::fs::create_dir_all(&ids).expect("create target/virt");
    VmConfig {
        vmm: repo.join("target/debug/pbt-vmm"),
        kernel: repo.join("guest/out/Image"),
        initrd: repo.join("guest/out/initrd.cpio.gz"),
        cpus: 2,
        memory_mib: 512,
        machine_id: ids.join(format!("{name}.machine-id")),
        disks: vec![],
        writable: None,
    }
}

fn boot(name: &str, mocks: Vec<Mock>) -> Vm {
    Vm::boot(&config(name), mocks).unwrap_or_else(|e| panic!("boot: {e}"))
}

/// Parses `clock <seconds>.<nanoseconds>` into seconds.
fn clock_of(output: &str) -> f64 {
    let line = output
        .lines()
        .find(|l| l.starts_with("clock "))
        .expect("a clock line");
    line["clock ".len()..].trim().parse().expect("a number")
}

fn set_clock(vm: &mut Vm, unix_seconds: i64) {
    let reply = vm
        .agent()
        .request(&Request::SetClock {
            unix_ns: unix_seconds * 1_000_000_000,
        })
        .unwrap();
    assert_eq!(reply, Reply::Done);
}

// Criterion 3: the agent sets and jumps CLOCK_REALTIME, and every runtime sees it.
#[test]
#[ignore]
fn clock_is_controlled_for_every_runtime() {
    let mut vm = boot("clock", vec![]);
    let y2001 = 978_307_200; // 2001-01-01T00:00:00Z
    for (label, target) in [("set", y2001), ("jump one day", y2001 + 86_400)] {
        set_clock(&mut vm, target);
        for probe in PROBES {
            let seen = clock_of(&vm.agent().run(&[probe, "clock"]).unwrap());
            println!("[clock] {label}: {probe} sees {seen:.3} (target {target})");
            assert!(
                (target as f64..target as f64 + 5.0).contains(&seen),
                "{probe} saw {seen} after {label} to {target}"
            );
        }
    }
}

// Criterion 4: file effects under the work directory are observed exactly.
#[test]
#[ignore]
fn file_effects_are_observed_exactly() {
    let mut vm = boot("files", vec![]);
    let script = [
        "/bin/probe-musl",
        "write",
        "new.txt",
        "a",
        "write",
        "existing.txt",
        "b",
        "rm",
        "doomed.txt",
        "write",
        "scratch.txt",
        "c",
        "rm",
        "scratch.txt",
    ];
    vm.agent().run(&script).unwrap();
    let effects = match vm.agent().request(&Request::FileEffects).unwrap() {
        Reply::FileEffects { effects } => effects,
        other => panic!("{other:?}"),
    };
    println!("[files] {effects:?}");
    let effects: Vec<(&str, Change)> = effects
        .iter()
        .map(|e: &FileEffect| (e.path.as_str(), e.change))
        .collect();
    assert_eq!(
        effects,
        vec![
            ("doomed.txt", Change::Deleted),
            ("existing.txt", Change::Modified),
            ("new.txt", Change::Created),
        ]
    );
}

// Criterion 2: every outbound connection is recorded, and mocks answer.
#[test]
#[ignore]
fn outbound_connections_are_recorded_and_mocked() {
    let a = SocketAddrV4::new(Ipv4Addr::new(1, 2, 3, 4), 80);
    let b = SocketAddrV4::new(Ipv4Addr::new(10, 9, 8, 7), 5432);
    let unmocked = SocketAddrV4::new(Ipv4Addr::new(8, 8, 8, 8), 53);
    let mocks = vec![
        Mock {
            endpoint: a,
            reply: b"mock-a".to_vec(),
        },
        Mock {
            endpoint: b,
            reply: b"mock-b".to_vec(),
        },
    ];
    let mut vm = boot("net", mocks);

    let out = vm
        .agent()
        .run(&["/bin/probe-go", "connect", "1.2.3.4", "80", "hello"])
        .unwrap();
    assert_eq!(out.trim(), "reply 1.2.3.4 80 mock-a");
    let out = vm
        .agent()
        .run(&["/bin/probe-musl", "connect", "10.9.8.7", "5432", "hi"])
        .unwrap();
    assert_eq!(out.trim(), "reply 10.9.8.7 5432 mock-b");
    let out = vm
        .agent()
        .run(&["/bin/probe-glibc", "connect", "8.8.8.8", "53", "x"])
        .unwrap();
    assert!(out.starts_with("error connect 8.8.8.8 53"), "{out}");

    let tcp = |destination| Outbound {
        protocol: Protocol::Tcp,
        destination,
    };
    let outbound = vm.outbound();
    println!("[net] {outbound:?}");
    assert_eq!(outbound, vec![tcp(a), tcp(b), tcp(unmocked)]);
}

fn percentile(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

/// Sends `ping` to the echo server and reads it back. It does not close its side first: Firecracker closes
/// both directions of a vsock connection when the host closes one.
fn echo(vm: &Vm) -> String {
    let mut s = vm.connect_port(8080).expect("connect to the SUT");
    s.write_all(b"ping").unwrap();
    let mut reply = [0; 4];
    s.read_exact(&mut reply).unwrap();
    String::from_utf8_lossy(&reply).into_owned()
}

// Criterion 1: cold boot and restore, each until a SUT answers.
#[test]
#[ignore]
fn boot_and_restore_times() {
    let config = config("timing");
    let runs = 20;

    let mut boots = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        let mut vm = Vm::boot(&config, vec![]).unwrap();
        let spawned = vm
            .agent()
            .request(&Request::Spawn {
                argv: vec!["/bin/probe-go".into(), "serve".into(), "8080".into()],
                cwd: None,
                env: vec![],
                ports: vec![8080],
                ready_timeout_ms: 5000,
                memory_limit: None,
            })
            .unwrap();
        assert_eq!(spawned, Reply::Ready);
        vm.agent()
            .request(&Request::Forward { port: 8080 })
            .unwrap();
        assert_eq!(echo(&vm), "ping");
        boots.push(t.elapsed());
    }

    // Save a VM whose SUT is up and forwarded.
    let state = repo().join("target/virt/timing.state");
    let mut vm = Vm::boot(&config, vec![]).unwrap();
    vm.agent()
        .request(&Request::Spawn {
            argv: vec!["/bin/probe-go".into(), "serve".into(), "8080".into()],
            cwd: None,
            env: vec![],
            ports: vec![8080],
            ready_timeout_ms: 5000,
            memory_limit: None,
        })
        .unwrap();
    vm.agent()
        .request(&Request::Forward { port: 8080 })
        .unwrap();
    assert_eq!(echo(&vm), "ping");
    let saved_clock = clock_of(&vm.agent().run(&["/bin/probe-go", "clock"]).unwrap());
    vm.pause().unwrap();
    let t = Instant::now();
    vm.save(&state).unwrap();
    let save_time = t.elapsed();
    drop(vm);
    // Firecracker keeps the guest's memory in a file of its own.
    let memory = std::path::PathBuf::from(format!("{}.mem", state.display()));
    let size = |path: &Path| std::fs::metadata(path).map_or(0, |m| m.len());
    let state_mib = (size(&state) + size(&memory)) as f64 / (1 << 20) as f64;

    let mut restores = Vec::new();
    let mut clock_after_restore = 0.0;
    for i in 0..runs {
        let t = Instant::now();
        let mut vm = Vm::restore(&config, &state, vec![], vec![], 8080)
            .unwrap_or_else(|e| panic!("restore {i}: {e}"));
        assert_eq!(echo(&vm), "ping", "restore {i}: the SUT does not answer");
        restores.push(t.elapsed());
        if i == 0 {
            clock_after_restore = clock_of(&vm.agent().run(&["/bin/probe-go", "clock"]).unwrap());
        }
    }

    boots.sort();
    restores.sort();
    println!(
        "[timing] cold boot to SUT answering: median {:?}, p95 {:?} (n={})",
        percentile(&boots, 0.5),
        percentile(&boots, 0.95),
        boots.len()
    );
    println!(
        "[timing] restore to SUT answering:   median {:?}, p95 {:?} (n={runs})",
        percentile(&restores, 0.5),
        percentile(&restores, 0.95)
    );
    println!("[timing] save took {save_time:?}; saved state is {state_mib:.1} MiB");
    println!(
        "[timing] guest clock: {saved_clock:.3} before save, {clock_after_restore:.3} after the first restore"
    );
}
