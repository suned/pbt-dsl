//! Rebuilding a test case without a command while shrinking (ADR 0068): the commands after a deleted one
//! are made again as the same commands, drawing whatever choices make them now, so that a command that
//! only kept a later command's choices in place can be deleted in one run.

use std::cell::RefCell;

use pbt_runtime::stateful::{self, Rebuilt, StateMachine};
use pbt_runtime::{Choices, Config, Kind, RunResult, Violation};

/// Pushes a value, or picks the value at a position among those pushed: the pick fails when it is 7. A
/// pick's position shifts when an earlier push is deleted, so the case `push 3, push 7, pick 1` cannot
/// lose its first command by deleting its choices alone.
#[derive(Debug, Clone, PartialEq)]
enum Cmd {
    Push(u64),
    /// The position picked, and the value found there, which is what the command means.
    Pick(usize, Option<u64>),
}

struct Picks {
    /// Steers the first test case to `push 3, push 7, pick 1`.
    first: RefCell<bool>,
    rebuilds: bool,
    rebuilding: RefCell<Option<(Vec<Rebuilt<Cmd>>, usize)>>,
}

impl Picks {
    fn new(rebuilds: bool) -> Self {
        Picks {
            first: RefCell::new(true),
            rebuilds,
            rebuilding: RefCell::new(None),
        }
    }
}

impl StateMachine for Picks {
    type Model = Vec<u64>;
    type Command = Cmd;
    type Sut = ();
    type Response = ();

    fn init_model(&self) -> Vec<u64> {
        Vec::new()
    }

    fn begin(&self, c: &mut Choices) {
        if self.first.replace(false) {
            // "one more?", push, 3; "one more?", push, 7; "one more?", pick, 1; no more.
            c.steer(&[1, 0, 3, 1, 0, 7, 1, 1, 1, 0]);
        } else if self.rebuilding.borrow().is_some() {
            c.steer(&[1]);
        }
    }

    fn gen_command(&self, model: &Vec<u64>, c: &mut Choices) -> Option<Cmd> {
        if let Some((steps, next)) = &mut *self.rebuilding.borrow_mut() {
            match &steps[*next].command {
                Cmd::Push(v) => c.steer(&[0, *v]),
                Cmd::Pick(_, value) => {
                    let at = value.and_then(|v| model.iter().position(|&x| x == v));
                    c.steer(&[1, at.map_or(9, |i| i as u64)]);
                }
            }
            *next += 1;
        }
        Some(if c.draw(1) == 0 {
            Cmd::Push(c.draw(9))
        } else {
            let at = c.draw(9) as usize;
            Cmd::Pick(at, model.get(at).copied())
        })
    }

    fn run(&self, _: &mut (), _: &Vec<u64>, _: &Cmd, c: &mut Choices) {
        let mut rebuilding = self.rebuilding.borrow_mut();
        if let Some((steps, next)) = &*rebuilding {
            if *next < steps.len() {
                c.steer(&[1]);
            } else {
                c.steer(&[0]);
                *rebuilding = None;
            }
        }
    }

    fn check(&self, model: &mut Vec<u64>, cmd: &Cmd, _: &()) -> Result<(), Violation> {
        match cmd {
            Cmd::Push(v) => model.push(*v),
            Cmd::Pick(_, Some(7)) => {
                return Err(Violation {
                    kind: Kind::Response,
                    check: "pick".into(),
                    expected: "not 7".into(),
                    observed: "7".into(),
                });
            }
            Cmd::Pick(..) => {}
        }
        Ok(())
    }

    fn rebuild(&self, steps: Vec<Rebuilt<Cmd>>) -> bool {
        if !self.rebuilds {
            return false;
        }
        *self.rebuilding.borrow_mut() = Some((steps, 0));
        true
    }
}

fn shrunk(machine: Picks, max_shrinks: usize) -> Vec<Cmd> {
    let config = Config {
        seed: 0,
        max_cases: 1,
        max_shrinks,
        ..Config::default()
    };
    let report = stateful::check(&machine, || (), &config, 10);
    assert!(
        matches!(report.result, RunResult::Failed(_)),
        "{:?}",
        report.result
    );
    report.steps
}

/// Deleting each of the three commands by its choices is tried first and passes: without `push 3`,
/// `pick 1` finds nothing. The fourth run rebuilds the case without `push 3`, and the pick picks 7 again,
/// at position 0.
const BUDGET: usize = 4;

#[test]
fn a_rebuilt_case_loses_the_push_its_pick_counted_past() {
    assert_eq!(
        shrunk(Picks::new(true), BUDGET),
        vec![Cmd::Push(7), Cmd::Pick(0, Some(7))]
    );
}

#[test]
fn a_machine_that_cannot_rebuild_keeps_the_push_within_the_same_budget() {
    assert_eq!(
        shrunk(Picks::new(false), BUDGET),
        vec![Cmd::Push(3), Cmd::Push(7), Cmd::Pick(1, Some(7))]
    );
}
