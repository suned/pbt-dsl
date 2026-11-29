//! Steering a test case's choices through a path found in the model (ADR 0058): what is steered is
//! recorded as any choice, a replay reads its record whatever is steered, and the steered commands do not
//! count towards the steps a test case may take.

use std::cell::Cell;

use pbt_runtime::stateful::{self, StateMachine};
use pbt_runtime::{Choices, Config, Kind, RunResult, Violation};

#[test]
fn steered_draws_are_recorded_and_replay() {
    let mut c = Choices::random(7);
    c.steer(&[3, 9]);
    c.steer_rest_zero(true);
    // A steered value is kept within the draw's bound.
    let drawn = [c.draw(5), c.draw(5), c.draw(5)];
    assert_eq!(drawn, [3, 5, 0]);
    assert!(c.steering());
    c.steer_rest_zero(false);
    assert!(!c.steering());
    let record = c.into_record().drawn;
    assert_eq!(record, [3, 5, 0]);

    let mut replay = Choices::replay(&record);
    replay.steer(&[1, 1, 1]);
    assert_eq!([replay.draw(5), replay.draw(5), replay.draw(5)], [3, 5, 0]);
}

/// Each command adds one; the bug is at 12, with at most 10 steps a test case. A machine that steers the
/// first test case through 12 commands reaches it, since steered commands do not count.
struct Steered {
    first: Cell<bool>,
}

impl StateMachine for Steered {
    type Model = u64;
    type Command = ();
    type Sut = ();
    type Response = ();

    fn init_model(&self) -> u64 {
        0
    }

    fn begin(&self, c: &mut Choices) {
        if self.first.replace(false) {
            // Each command's "one more?" draws 1; the twelfth's is the last steered.
            c.steer(&[1; 12]);
        }
    }

    fn gen_command(&self, _: &u64, _: &mut Choices) -> Option<()> {
        Some(())
    }

    fn run(&self, _: &mut (), _: &u64, _: &(), _: &mut Choices) {}

    fn check(&self, model: &mut u64, _: &(), _: &()) -> Result<(), Violation> {
        *model += 1;
        if *model == 12 {
            return Err(Violation {
                kind: Kind::Response,
                check: "twelve".into(),
                expected: String::new(),
                observed: String::new(),
            });
        }
        Ok(())
    }
}

#[test]
fn steered_commands_do_not_count_towards_the_steps() {
    let machine = Steered {
        first: Cell::new(true),
    };
    let config = Config {
        seed: 3,
        max_cases: 1,
        ..Config::default()
    };
    let report = stateful::check(&machine, || (), &config, 10);
    assert!(
        matches!(report.result, RunResult::Failed(_)),
        "{:#?}",
        report.result
    );
}
