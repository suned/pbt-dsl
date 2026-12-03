//! An experiment in checking how an operation's time grows with the data, rather than bounding it in
//! milliseconds (open question "Bounds on growth"): whether timing `kv-store`'s get at several sizes of the
//! store, on one host, tells a get that is constant in the number of keys from one that scans them
//! (`--variant scan-get`, which `expected.json` does not list). Not a test: it asserts nothing about the
//! times.
//!
//! For each variant and size it restores the service's VM, stores that many keys over one connection, then
//! times gets of stored keys chosen at random, each on a connection of its own as a test case's requests
//! are, and appends one JSON line per get to `PBT_REQUEST_TIMES`, with the size and the CPU time the
//! service used. `PBT_GROWTH_SIZES` (comma-separated) and `PBT_GROWTH_GETS` change the sizes and the number
//! of gets at each.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it with
//! `scripts/measure-growth.sh`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use common::{KV_STORE, Mode, env_or};
use pbt::RunOptions;
use pbt_runner::{CpuUsage, Stream};

const PORT: &str = "kv_store.api";
/// How many requests are written before their responses are read, while the store is filled.
const BATCH: usize = 100;

/// Writes `requests`, then reads a response for each, returning their statuses.
fn exchange(stream: &mut dyn Stream, requests: &[String]) -> Vec<u16> {
    for r in requests {
        stream.write_all(r.as_bytes()).expect("write a request");
    }
    let mut reader = BufReader::new(stream);
    (0..requests.len())
        .map(|_| {
            let mut status = String::new();
            reader.read_line(&mut status).expect("read a status line");
            let code = status
                .split_whitespace()
                .nth(1)
                .and_then(|c| c.parse().ok())
                .unwrap_or_else(|| panic!("a status line: {status:?}"));
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).expect("read a header");
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().expect("a length");
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("read a body");
            code
        })
        .collect()
}

fn request(method: &str, key: &str, body: &str) -> String {
    format!(
        "{method} /kv/{key} HTTP/1.1\r\nHost: kv\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn diff(a: Option<CpuUsage>, b: Option<CpuUsage>) -> serde_json::Value {
    match (a, b) {
        (Some(a), Some(b)) => serde_json::json!({
            "usage_us": b.usage.saturating_sub(a.usage),
            "machine_steal_us": b.machine_steal.saturating_sub(a.machine_steal),
            "instructions": a.instructions.zip(b.instructions).map(|(a, b)| b.saturating_sub(a)),
        }),
        _ => serde_json::Value::Null,
    }
}

/// A small generator, so that the keys asked for are the same in every run.
fn next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state >> 33
}

fn record(variant: &str) {
    assert!(
        pbt_runtime::request_times::enabled(),
        "set PBT_REQUEST_TIMES to the file to record to"
    );
    let sizes: Vec<usize> = std::env::var("PBT_GROWTH_SIZES")
        .unwrap_or_else(|_| "1,1000,3000,10000,30000".into())
        .split(',')
        .map(|s| s.trim().parse().expect("PBT_GROWTH_SIZES: whole numbers"))
        .collect();
    let gets = env_or("PBT_GROWTH_GETS", 60);
    let label = format!("kv-store/{variant}");

    let dir = common::dir(&KV_STORE, Mode::Vm);
    let spec = common::spec(&dir, &KV_STORE);
    let options = RunOptions {
        extra_args: vec!["--variant".into(), variant.into()],
        cache: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pbt-cache")),
        ..RunOptions::default()
    };
    let (mut factory, _) =
        pbt::sut_factory(&spec, &dir, &options).unwrap_or_else(|e| panic!("set up: {e:?}"));
    let mut rng = 1;
    for &size in &sizes {
        let mut ports = factory();
        let sut = ports.sut(PORT).expect("the service's port");

        let filled = Instant::now();
        let mut stream = sut.connect().expect("connect");
        stream.set_timeout(Some(Duration::from_secs(30))).ok();
        let keys: Vec<String> = (0..size).map(|i| format!("key-{i}")).collect();
        for batch in keys.chunks(BATCH) {
            let requests: Vec<String> = batch.iter().map(|k| request("PUT", k, "v")).collect();
            let statuses = exchange(&mut *stream, &requests);
            assert!(statuses.iter().all(|&s| s == 201), "PUT: {statuses:?}");
        }
        drop(stream);
        let filled = filled.elapsed();

        let mut times = Vec::new();
        for _ in 0..gets {
            let key = &keys[next(&mut rng) as usize % keys.len()];
            let before = sut.cpu_usage().ok().flatten();
            let mut stream = sut.connect().expect("connect");
            let start = Instant::now();
            let statuses = exchange(&mut *stream, &[request("GET", key, "")]);
            let elapsed = start.elapsed();
            drop(stream);
            let after = sut.cpu_usage().ok().flatten();
            assert_eq!(statuses, [200], "GET {key}");
            times.push(elapsed);
            pbt_runtime::request_times::write(
                &serde_json::json!({
                    "label": label,
                    "port": PORT,
                    "action": "get",
                    "size": size,
                    "elapsed_us": elapsed.as_micros() as u64,
                    "cpu_response": diff(before, after),
                })
                .to_string(),
            );
        }
        times.sort();
        println!(
            "[{label}] {size} keys stored in {filled:.1?}; get median {:.2?}",
            times[times.len() / 2]
        );
    }
}

#[test]
#[ignore]
fn kv_store_get() {
    for variant in ["correct", "scan-get"] {
        record(variant);
    }
}
