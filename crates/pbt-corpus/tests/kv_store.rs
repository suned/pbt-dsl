//! Acceptance test for `corpus/kv-store` (ADR 0004): the correct version raises no violation across many
//! seeds, and every planted bug is caught with the expected kind and shrunk to no larger than its known
//! minimal case. Metrics are printed; run with `--nocapture` to see them.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

use pbt_corpus::expected::{Manifest, Step, entry_dir};
use pbt_corpus::kv_store::{Command, KvStore};
use pbt_corpus::shape::{Size, same_shape};
use pbt_runtime::stateful::{self, Report};
use pbt_runtime::{Config, RunResult};

const MAX_STEPS: usize = 20;

fn env_or(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn run(manifest: &Manifest, variant: &str, seed: u64, max_cases: usize) -> Report<Command> {
    let config = Config {
        seed,
        max_cases,
        ..Config::default()
    };
    let new_sut = KvStore::new_sut(manifest.argv(variant), entry_dir("kv-store"));
    stateful::check(&KvStore, new_sut, &config, MAX_STEPS)
}

fn render(steps: &[Step]) -> String {
    steps
        .iter()
        .map(|s| {
            let mut out = s.op.clone();
            for arg in [&s.key, &s.value].into_iter().flatten() {
                out.push_str(&format!(" {arg:?}"));
            }
            out
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn assert_no_violation(variant: &str) {
    let manifest = Manifest::load(&entry_dir("kv-store"));
    let cases = env_or("PBT_CASES", 100);
    for seed in 0..env_or("PBT_SEEDS", 5) as u64 {
        let report = run(&manifest, variant, seed, cases);
        let steps: Vec<Step> = report.steps.iter().map(Command::to_step).collect();
        match report.result {
            RunResult::Passed { cases } => {
                println!("[{variant}] seed {seed}: {cases} cases, no violation")
            }
            other => panic!(
                "[{variant}] false alarm with seed {seed}: {other:?}\n  steps: {}",
                render(&steps)
            ),
        }
    }
}

fn assert_caught(variant: &str) {
    let manifest = Manifest::load(&entry_dir("kv-store"));
    let expected = &manifest.variants[variant];
    let kind = expected
        .violation
        .as_deref()
        .expect("a bug variant has a violation kind");
    let minimal = &expected.minimal_case;

    let report = run(&manifest, variant, 0, env_or("PBT_CASES", 500));
    let steps: Vec<Step> = report.steps.iter().map(Command::to_step).collect();
    let failure = match report.result {
        RunResult::Failed(f) => f,
        other => panic!("[{variant}] bug not caught: {other:?}"),
    };

    let (size, minimal_size) = (Size::of(&steps), Size::of(minimal));
    println!(
        "[{variant}] caught after {} cases, {} shrink attempts\n  shrunk:  {}  ({} steps, {} chars)\n  minimal: {}  ({} steps, {} chars)\n  same shape: {}",
        failure.cases_to_detect,
        failure.shrink_attempts,
        render(&steps),
        size.steps,
        size.chars,
        render(minimal),
        minimal_size.steps,
        minimal_size.chars,
        same_shape(&steps, minimal),
    );

    assert_eq!(
        failure.violation.kind.as_str(),
        kind,
        "[{variant}] wrong kind: {:?}",
        failure.violation
    );
    assert!(
        size.within(minimal_size),
        "[{variant}] shrunk case {size:?} is larger than the known minimal case {minimal_size:?}"
    );
}

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("kv-store"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "correct",
            "delete-noop",
            "empty-value-crash",
            "size-overcount",
            "stale-overwrite"
        ]
    );
}

#[test]
fn correct() {
    assert_no_violation("correct");
}

#[test]
fn delete_noop() {
    assert_caught("delete-noop");
}

#[test]
fn empty_value_crash() {
    assert_caught("empty-value-crash");
}

#[test]
fn size_overcount() {
    assert_caught("size-overcount");
}

#[test]
fn stale_overwrite() {
    assert_caught("stale-overwrite");
}
