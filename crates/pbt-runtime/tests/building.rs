//! Building on test cases that reached something new (ADR 0057), with a counter that goes up by one a step
//! and fails at a value more steps away than a test case may take.

use std::cell::Cell;

use pbt_runtime::stateful::{self, StateMachine};
use pbt_runtime::{Choices, Config, Kind, RunResult, Violation};

/// A counter, each command adding one, that fails at `bug`. Each test case that takes the counter higher
/// than any before it reached something new.
struct Counter {
    bug: u64,
    highest: Cell<u64>,
    new: Cell<bool>,
}

impl Counter {
    fn new(bug: u64) -> Counter {
        Counter {
            bug,
            highest: Cell::new(0),
            new: Cell::new(false),
        }
    }
}

impl StateMachine for Counter {
    type Model = u64;
    type Command = ();
    type Sut = ();
    type Response = ();

    fn init_model(&self) -> u64 {
        0
    }

    fn gen_command(&self, _: &u64, _: &mut Choices) -> Option<()> {
        Some(())
    }

    fn run(&self, _: &mut (), _: &u64, _: &(), _: &mut Choices) {}

    fn check(&self, model: &mut u64, _: &(), _: &()) -> Result<(), Violation> {
        *model += 1;
        if *model == self.bug {
            return Err(Violation {
                kind: Kind::Response,
                check: "count".into(),
                expected: format!("below {}", self.bug),
                observed: model.to_string(),
            });
        }
        Ok(())
    }

    fn finish(&self, _: &mut (), model: &mut u64) -> Result<(), Violation> {
        if *model > self.highest.get() {
            self.highest.set(*model);
            self.new.set(true);
        }
        Ok(())
    }

    fn reached_new(&self) -> bool {
        self.new.replace(false)
    }
}

fn config(seed: u64) -> Config {
    Config {
        seed,
        max_cases: 300,
        ..Config::default()
    }
}

/// No single test case of up to 20 steps reaches 30, but one that builds on others does, and its failure,
/// longer than 20 steps, is replayed and shrunk whole.
#[test]
fn a_test_case_builds_on_one_that_reached_further() {
    for seed in 0..20 {
        let report = stateful::check(&Counter::new(30), || (), &config(seed), 20);
        let RunResult::Failed(f) = report.result else {
            panic!("seed {seed}: not found: {:?}", report.result);
        };
        assert_eq!(f.violation.observed, "30", "seed {seed}");
        assert_eq!(report.steps.len(), 30, "seed {seed}");
    }
}

/// A machine that reaches nothing new runs as before: every test case afresh, within the limit.
#[test]
fn without_anything_new_no_test_case_is_longer_than_the_limit() {
    struct Plain(Counter);
    impl StateMachine for Plain {
        type Model = u64;
        type Command = ();
        type Sut = ();
        type Response = ();
        fn init_model(&self) -> u64 {
            0
        }
        fn gen_command(&self, m: &u64, c: &mut Choices) -> Option<()> {
            self.0.gen_command(m, c)
        }
        fn run(&self, _: &mut (), _: &u64, _: &(), _: &mut Choices) {}
        fn check(&self, m: &mut u64, cmd: &(), r: &()) -> Result<(), Violation> {
            self.0.check(m, cmd, r)
        }
    }
    let report = stateful::check(&Plain(Counter::new(30)), || (), &config(0), 20);
    assert!(
        matches!(report.result, RunResult::Passed { cases: 300 }),
        "{:?}",
        report.result
    );
}
