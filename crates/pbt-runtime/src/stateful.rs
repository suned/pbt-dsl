//! Stateful testing: generate commands from a model, run them against the SUT, and check each response.

use std::cell::RefCell;

use crate::choices::Choices;
use crate::generate::more;
use crate::search::{self, Config, Outcome, RunResult, Violation};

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
    profile::report();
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
    let mut model = machine.init_model();
    let mut sut = profile::time(0, new_sut);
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
            let command = machine.gen_command(&model, c)?;
            let response = profile::time(1, || machine.run(&mut sut, &model, &command, c));
            Some((command, response))
        }) else {
            break;
        };
        steps.push(command.clone());
        if let Err(v) = profile::time(2, || machine.check(&mut model, &command, &response)) {
            profile::time(4, || drop(sut));
            return Outcome::Fail(v);
        }
    }
    let outcome = match profile::time(3, || machine.finish(&mut sut, &mut model)) {
        Ok(()) => Outcome::Pass,
        Err(v) => Outcome::Fail(v),
    };
    profile::time(4, || drop(sut));
    outcome
}

/// TEMPORARY: where a test case's time goes, with `PBT_PROFILE` set: totals for each phase, printed when a
/// check ends.
mod profile {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const PHASES: [&str; 5] = ["new_sut", "run", "check", "finish", "drop"];
    static TOTALS: Mutex<[(Duration, u64); 5]> = Mutex::new([(Duration::ZERO, 0); 5]);

    fn on() -> bool {
        std::env::var_os("PBT_PROFILE").is_some()
    }

    pub fn time<T>(phase: usize, f: impl FnOnce() -> T) -> T {
        if !on() {
            return f();
        }
        let t = Instant::now();
        let out = f();
        let mut totals = TOTALS.lock().expect("profile");
        totals[phase].0 += t.elapsed();
        totals[phase].1 += 1;
        out
    }

    pub fn report() {
        if !on() {
            return;
        }
        let mut totals = TOTALS.lock().expect("profile");
        let all: Duration = totals.iter().map(|t| t.0).sum();
        let cases = totals[0].1.max(1);
        let mut line = format!("[profile] {cases} cases, {:?} per case:", all / cases as u32);
        for (name, (d, n)) in PHASES.iter().zip(totals.iter()) {
            let per = if *n == 0 { Duration::ZERO } else { *d / *n as u32 };
            line.push_str(&format!(
                " {name} {:?}/case ({n} x {per:?}, {:.0}%);",
                *d / cases as u32,
                100.0 * d.as_secs_f64() / all.as_secs_f64().max(1e-9)
            ));
        }
        eprintln!("{line}");
        *totals = [(Duration::ZERO, 0); 5];
    }
}
