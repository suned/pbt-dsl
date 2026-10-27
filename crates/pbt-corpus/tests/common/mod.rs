//! Assertions shared by the kv-store acceptance tests, whichever runner starts the SUT. The specification
//! is `corpus/kv-store/kv-store.pbt`.

use pbt_corpus::expected::{Manifest, Step, entry_dir};
use pbt_corpus::shape::{Size, same_shape};
use pbt_dsl::{Call, Spec};
use pbt_runner::Sut;
use pbt_runtime::stateful::{self, Report};
use pbt_runtime::{Config, RunResult};

pub const MAX_STEPS: usize = 20;

pub fn env_or(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Makes the SUT factory for a variant: a fresh SUT per test case.
pub type Runner = dyn Fn(&Manifest, &str) -> Box<dyn FnMut() -> Box<dyn Sut>>;

fn spec() -> Spec {
    Spec::load(&entry_dir("kv-store").join("kv-store.pbt")).unwrap_or_else(|e| panic!("{e}"))
}

/// A call in the form `expected.json` uses.
fn to_step(call: &Call) -> Step {
    Step {
        op: call.action.clone(),
        key: call.text_arg("key").map(Into::into),
        value: call.text_arg("value").map(Into::into),
    }
}

fn run(
    runner: &Runner,
    manifest: &Manifest,
    variant: &str,
    seed: u64,
    max_cases: usize,
) -> Report<Call> {
    let config = Config {
        seed,
        max_cases,
        ..Config::default()
    };
    let spec = spec();
    let mut new_sut = runner(manifest, variant);
    stateful::check(&spec, || spec.ports(new_sut()), &config, MAX_STEPS)
}

pub fn render(steps: &[Step]) -> String {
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

/// Checks that `variant` raises no violation, over `PBT_SEEDS` runs (default `seeds`) of `PBT_CASES` test
/// cases (default `cases`).
pub fn assert_no_violation(runner: &Runner, variant: &str, seeds: usize, cases: usize) {
    let manifest = Manifest::load(&entry_dir("kv-store"));
    let cases = env_or("PBT_CASES", cases);
    for seed in 0..env_or("PBT_SEEDS", seeds) as u64 {
        let report = run(runner, &manifest, variant, seed, cases);
        let steps: Vec<Step> = report.steps.iter().map(to_step).collect();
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

/// Checks that `variant`'s bug is caught within `PBT_CASES` test cases (default `cases`), with the
/// expected kind, and shrunk to no larger than the known minimal case.
pub fn assert_caught(runner: &Runner, variant: &str, cases: usize) {
    let manifest = Manifest::load(&entry_dir("kv-store"));
    let expected = &manifest.variants[variant];
    let kind = expected
        .violation
        .as_deref()
        .expect("a bug variant has a violation kind");
    let minimal = &expected.minimal_case;

    let report = run(runner, &manifest, variant, 0, env_or("PBT_CASES", cases));
    let steps: Vec<Step> = report.steps.iter().map(to_step).collect();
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
