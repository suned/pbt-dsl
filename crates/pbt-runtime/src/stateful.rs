//! Stateful testing: generate commands from a model, run them against the SUT, and check each response.

use std::cell::RefCell;

use crate::choices::Choices;
use crate::generate::more;
use crate::search::{self, Config, Outcome, RunResult, Violation};
use crate::timing;

pub trait StateMachine {
    type Model;
    type Command: Clone;
    type Sut;
    type Response;

    fn init_model(&self) -> Self::Model;

    /// Called once before the run, with its seed, such as to search the model (ADR 0058).
    fn prepare(&self, _seed: u64) {}

    /// Called with each test case's choices before its first command, such as to steer them (ADR 0058).
    fn begin(&self, _c: &mut Choices) {}

    /// The next command, or `None` when no command can be chosen in this model, which ends the test case.
    fn gen_command(&self, model: &Self::Model, c: &mut Choices) -> Option<Self::Command>;

    /// Runs a command against the SUT. The model is the state before the command, which the machine may
    /// read to decide how to run it, such as how long to wait for a response (ADR 0030). What the machine
    /// draws while it runs, such as an imitated dependency's answers (ADR 0031), belongs to the command.
    fn run(
        &self,
        sut: &mut Self::Sut,
        model: &Self::Model,
        command: &Self::Command,
        c: &mut Choices,
    ) -> Self::Response;

    /// Checks a response against the model, and advances the model past the command.
    fn check(
        &self,
        model: &mut Self::Model,
        command: &Self::Command,
        response: &Self::Response,
    ) -> Result<(), Violation>;

    /// Checks what can only be checked once the test case has run its last command, such as what is still
    /// owed then (ADR 0052). It runs after every test case that no command has failed.
    fn finish(&self, _sut: &mut Self::Sut, _model: &mut Self::Model) -> Result<(), Violation> {
        Ok(())
    }

    /// Whether the test case that has just finished reached something no earlier one of the run did, so
    /// that later test cases may build on it (ADR 0057). Asked once after each test case.
    fn reached_new(&self) -> bool {
        false
    }
}

/// The result of a stateful run, with the commands of the shrunk case when it failed.
#[derive(Debug)]
pub struct Report<C> {
    pub result: RunResult,
    pub steps: Vec<C>,
}

/// Runs command sequences of up to `max_steps` commands, each against a fresh SUT from `new_sut`. The
/// commands a test case replays from another it builds on do not count (ADR 0057), nor those of a path
/// the machine steers it through (ADR 0058).
pub fn check<M: StateMachine>(
    machine: &M,
    new_sut: impl FnMut() -> M::Sut,
    config: &Config,
    max_steps: usize,
) -> Report<M::Command> {
    machine.prepare(config.seed);
    let new_sut = RefCell::new(new_sut);
    let last_steps = RefCell::new(Vec::new());
    let mut test = |c: &mut Choices| {
        let mut steps = last_steps.borrow_mut();
        steps.clear();
        run_case(
            machine,
            &mut *new_sut.borrow_mut(),
            max_steps,
            c,
            &mut steps,
        )
    };
    let result = search::run_building(config, &mut test, || machine.reached_new());
    let steps = match &result {
        RunResult::Passed { .. } => Vec::new(),
        RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. } => {
            search::replay(&mut test, &f.choices);
            last_steps.borrow().clone()
        }
    };
    Report { result, steps }
}

fn run_case<M: StateMachine>(
    machine: &M,
    new_sut: &mut impl FnMut() -> M::Sut,
    max_steps: usize,
    c: &mut Choices,
    steps: &mut Vec<M::Command>,
) -> Outcome {
    let _case = timing::start("case");
    let mut model = machine.init_model();
    let sut = timing::time("case.set-up", &mut *new_sut);
    // Dropped last, so that tearing the SUT down is measured on its own.
    let mut sut = TornDown(Some(sut));
    let sut = sut.0.as_mut().expect("the SUT");
    machine.begin(c);
    let mut counted = 0;
    while counted < max_steps {
        // Only commands drawn at random count: a replay is as long as its record, a test case that builds
        // on another goes on from where that one ended (ADR 0057), and one steered through a path found in
        // the model goes on from the path's end (ADR 0058).
        if c.generating() && !c.steering() {
            counted += 1;
        }
        // The "one more command?" choice is inside the command's span, and so is what the command draws
        // while it runs, so deleting the span deletes the whole command.
        let Some((command, response)) = c.span(|c| {
            if !more(c, 9) {
                c.stopped = true;
                return None;
            }
            let command = timing::time("case.generate", || machine.gen_command(&model, c))?;
            let response = timing::time("case.step", || machine.run(sut, &model, &command, c));
            Some((command, response))
        }) else {
            break;
        };
        steps.push(command.clone());
        if let Err(v) = timing::time("case.check", || {
            machine.check(&mut model, &command, &response)
        }) {
            return Outcome::Fail(v);
        }
    }
    match timing::time("case.finish", || machine.finish(sut, &mut model)) {
        Ok(()) => Outcome::Pass,
        Err(v) => Outcome::Fail(v),
    }
}

/// Drops the SUT it holds as phase `case.tear-down` (`timing`).
struct TornDown<S>(Option<S>);

impl<S> Drop for TornDown<S> {
    fn drop(&mut self) {
        let sut = self.0.take();
        timing::time("case.tear-down", || drop(sut));
    }
}
