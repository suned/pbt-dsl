//! What the SUT's processes wrote, recorded in the replays that confirm a failure and shown step by step
//! (ADR 0079), with a counter whose SUT writes a line for each step it runs.

use std::cell::{Cell, RefCell};

use pbt_runtime::stateful::{self, StateMachine, Written};
use pbt_runtime::{Choices, Config, Kind, RunResult, Violation};

/// A counter that fails at 3. Its SUT writes `started` when it is made and `step <n>` when it runs a
/// command; `asked` counts the times its output was taken.
struct Counter {
    asked: Cell<usize>,
}

impl StateMachine for Counter {
    type Model = u64;
    type Command = ();
    type Sut = RefCell<Vec<String>>;
    type Response = ();

    fn init_model(&self) -> u64 {
        0
    }

    fn gen_command(&self, _: &u64, _: &mut Choices) -> Option<()> {
        Some(())
    }

    fn run(&self, sut: &mut Self::Sut, model: &u64, _: &(), _: &mut Choices) {
        sut.borrow_mut().push(format!("step {}", model + 1));
    }

    fn check(&self, model: &mut u64, _: &(), _: &()) -> Result<(), Violation> {
        *model += 1;
        if *model == 3 {
            return Err(Violation {
                kind: Kind::Response,
                check: "count".into(),
                expected: "below 3".into(),
                observed: model.to_string(),
            });
        }
        Ok(())
    }

    fn output(&self, sut: &mut Self::Sut) -> Vec<Written> {
        self.asked.set(self.asked.get() + 1);
        let lines = std::mem::take(&mut *sut.borrow_mut());
        if lines.is_empty() {
            return Vec::new();
        }
        vec![Written {
            process: "counter".into(),
            text: lines.iter().map(|l| format!("{l}\n")).collect(),
            lost: 0,
        }]
    }
}

#[test]
fn each_step_shows_what_was_written_while_it_ran() {
    let machine = Counter {
        asked: Cell::new(0),
    };
    let config = Config {
        seed: 1,
        ..Config::default()
    };
    let new_sut = || RefCell::new(vec!["started".to_string()]);
    let report = stateful::check(&machine, new_sut, &config, 20);
    let RunResult::Failed(_) = report.result else {
        panic!("not found: {:?}", report.result);
    };
    assert_eq!(report.steps.len(), 3);
    let texts: Vec<Vec<&str>> = report
        .output
        .iter()
        .map(|s| s.iter().map(|w| w.text.as_str()).collect())
        .collect();
    assert_eq!(
        texts,
        [
            vec!["started\n"],
            vec!["step 1\n"],
            vec!["step 2\n"],
            vec!["step 3\n"]
        ]
    );
    // Only the confirmation replays ask: once before the first step and once after each, three times.
    assert_eq!(machine.asked.get(), 3 * 4);
}
