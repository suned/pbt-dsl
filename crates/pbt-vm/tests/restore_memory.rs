//! How a restore's time depends on the guest's memory, alone and with others restoring at the same time.
//! Run with:
//!
//! ```sh
//! devbox run -- cargo test -p pbt-vm --test restore_memory -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::time::{Duration, Instant};

use pbt_agent_proto::{Reply, Request};
use pbt_vm::{Vm, VmConfig};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config(memory_mib: u64) -> VmConfig {
    let repo = repo();
    let ids = repo.join("target/virt");
    std::fs::create_dir_all(&ids).expect("create target/virt");
    VmConfig {
        vmm: repo.join("target/debug/pbt-vmm"),
        kernel: repo.join("guest/out/Image"),
        initrd: repo.join("guest/out/initrd.cpio.gz"),
        cpus: 2,
        memory_mib,
        machine_id: ids.join(format!("memory-{memory_mib}.machine-id")),
        disks: vec![],
        writable: None,
    }
}

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

#[test]
#[ignore]
fn restore_time_by_memory() {
    let runs = 15;
    for memory_mib in [128, 256, 512, 1024] {
        let config = config(memory_mib);
        let state = repo().join(format!("target/virt/memory-{memory_mib}.vzstate"));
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
        vm.pause().unwrap();
        vm.save(&state).unwrap();
        drop(vm);
        let state_mib = std::fs::metadata(&state).unwrap().len() as f64 / (1 << 20) as f64;

        let mut alone = Vec::new();
        for _ in 0..runs {
            let t = Instant::now();
            let vm = Vm::restore(&config, &state, vec![], vec![], 8080).unwrap();
            alone.push(t.elapsed());
            drop(vm);
        }
        let mut three = Vec::new();
        for _ in 0..runs / 3 {
            std::thread::scope(|s| {
                let handles: Vec<_> = (0..3)
                    .map(|_| {
                        s.spawn(|| {
                            let t = Instant::now();
                            let vm = Vm::restore(&config, &state, vec![], vec![], 8080).unwrap();
                            let took = t.elapsed();
                            drop(vm);
                            took
                        })
                    })
                    .collect();
                three.extend(handles.into_iter().map(|h| h.join().unwrap()));
            });
        }
        println!(
            "[restore] {memory_mib:5} MiB: state {state_mib:6.1} MiB, alone median {:?}, three at once median {:?}",
            median(alone),
            median(three)
        );
        let _ = std::fs::remove_file(&state);
    }
}
