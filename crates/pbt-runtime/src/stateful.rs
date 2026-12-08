//! Stateful testing: generate commands from a model, run them against the SUT, and check each response.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::choices::{Choices, Record, Span};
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

    /// What each of the SUT's processes has written since this was last asked, or since it started
    /// (ADR 0079). Asked at every step boundary of a replay that confirms a failure, and only then.
    fn output(&self, _sut: &mut Self::Sut) -> Vec<Written> {
        Vec::new()
    }

    /// Makes the next test case that starts afresh run `steps` as the same commands, drawing whatever
    /// choices make them now, and skipping one that cannot be made: the shrinker's rebuilding of a case
    /// without some of its commands. Returns whether the machine can.
    fn rebuild(&self, _steps: Vec<Rebuilt<Self::Command>>) -> bool {
        false
    }
}

/// A command of a test case being rebuilt: the command, the choices its span drew, and the spans inside
/// it, relative to its start.
#[derive(Debug, Clone)]
pub struct Rebuilt<C> {
    pub command: C,
    pub drawn: Vec<u64>,
    pub spans: Vec<Span>,
}

/// What one process of the SUT wrote over a stretch of a test case (ADR 0079).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// The process, by the name the specification gives it.
    pub process: String,
    pub text: String,
    /// How many bytes it wrote before `text` that were not kept.
    pub lost: u64,
}

/// A confirmation replay: its choices, its outcome, and what the processes wrote in it.
type Confirmed = (Vec<u64>, Outcome, Vec<Vec<Written>>);

/// The result of a stateful run, with the commands of the shrunk case when it failed.
#[derive(Debug)]
pub struct Report<C> {
    pub result: RunResult,
    pub steps: Vec<C>,
    /// When it failed, what the processes wrote in a confirmation replay that failed the same way: first
    /// what they wrote before the first step, then what they wrote during each step (ADR 0079). Empty when
    /// no replay recorded it.
    pub output: Vec<Vec<Written>>,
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
    check_lengths(machine, new_sut, config, 0, max_steps)
}

/// [`check`], with every test case generated at least `min_steps` commands long, unless a command cannot
/// be drawn: for measuring many steps against few SUTs, not for finding bugs, as such cases shrink poorly.
pub fn check_lengths<M: StateMachine>(
    machine: &M,
    new_sut: impl FnMut() -> M::Sut,
    config: &Config,
    min_steps: usize,
    max_steps: usize,
) -> Report<M::Command> {
    machine.prepare(config.seed);
    let new_sut = RefCell::new(new_sut);
    let last_steps = RefCell::new(Vec::new());
    // The commands of every test case run, by its choices, for rebuilding one without some of them.
    let commands_of: RefCell<HashMap<Vec<u64>, Vec<M::Command>>> = RefCell::new(HashMap::new());
    // What each confirmation replay's processes wrote, with its choices and its outcome (ADR 0079).
    let confirmed: RefCell<Vec<Confirmed>> = RefCell::new(Vec::new());
    let run_one = |c: &mut Choices| {
        let mut steps = last_steps.borrow_mut();
        steps.clear();
        let mut output = c.is_confirming().then(Vec::new);
        let outcome = run_case(
            machine,
            &mut *new_sut.borrow_mut(),
            (min_steps, max_steps),
            c,
            &mut steps,
            &mut output,
        );
        commands_of
            .borrow_mut()
            .insert(c.drawn().to_vec(), steps.clone());
        if let Some(output) = output {
            confirmed
                .borrow_mut()
                .push((c.drawn().to_vec(), outcome.clone(), output));
        }
        outcome
    };
    let mut test = |c: &mut Choices| run_one(c);
    let mut rebuild = |record: &Record, delete: &[usize]| {
        let outer = record.outermost();
        let steps: Vec<Rebuilt<M::Command>> = {
            let commands = commands_of.borrow();
            let commands = commands.get(&record.drawn)?;
            if outer.len() < commands.len() {
                return None;
            }
            commands
                .iter()
                .zip(&outer)
                .enumerate()
                .filter(|(i, _)| !delete.contains(i))
                .map(|(_, (command, s))| Rebuilt {
                    command: command.clone(),
                    drawn: record.drawn[s.start..s.end].to_vec(),
                    spans: record
                        .spans
                        .iter()
                        .filter(|t| s.start <= t.start && t.end <= s.end && t.len() < s.len())
                        .map(|t| Span {
                            start: t.start - s.start,
                            end: t.end - s.start,
                        })
                        .collect(),
                })
                .collect()
        };
        if !machine.rebuild(steps) {
            return None;
        }
        let mut c = Choices::random(0);
        let outcome = run_one(&mut c);
        Some((outcome, c.into_record()))
    };
    let result = search::run_building(config, &mut test, || machine.reached_new(), &mut rebuild);
    let (steps, output) = match &result {
        RunResult::Passed { .. } => (Vec::new(), Vec::new()),
        RunResult::Failed(f) | RunResult::Nondeterministic { failure: f, .. } => {
            // From the first confirmation replay of the reported case that failed the same way.
            let output = confirmed
                .take()
                .into_iter()
                .find(|(drawn, outcome, _)| {
                    *drawn == f.choices
                        && matches!(outcome, Outcome::Fail(v) if v.same_failure(&f.violation))
                })
                .map(|(_, _, output)| output)
                .unwrap_or_default();
            search::replay(&mut test, &f.choices);
            (last_steps.borrow().clone(), output)
        }
    };
    Report {
        result,
        steps,
        output,
    }
}

fn run_case<M: StateMachine>(
    machine: &M,
    new_sut: &mut impl FnMut() -> M::Sut,
    (min_steps, max_steps): (usize, usize),
    c: &mut Choices,
    steps: &mut Vec<M::Command>,
    output: &mut Option<Vec<Vec<Written>>>,
) -> Outcome {
    let _case = timing::start("case");
    let mut model = machine.init_model();
    let sut = timing::time("case.set-up", &mut *new_sut);
    // Dropped last, so that tearing the SUT down is measured on its own.
    let mut sut = TornDown(Some(sut));
    let sut = sut.0.as_mut().expect("the SUT");
    machine.begin(c);
    // While confirming, what the processes wrote is taken at every step boundary: first what they wrote
    // before the first step, then during each (ADR 0079).
    let mut take_output = |sut: &mut M::Sut| {
        if let Some(output) = output.as_mut() {
            output.push(machine.output(sut));
        }
    };
    take_output(sut);
    let mut counted = 0;
    while counted < max_steps {
        // A test case shorter than `min_steps` draws no "one more command?" choice: it always goes on.
        let at_least = c.generating() && !c.steering() && counted < min_steps;
        // Only commands drawn at random count: a replay is as long as its record, a test case that builds
        // on another goes on from where that one ended (ADR 0057), and one steered through a path found in
        // the model goes on from the path's end (ADR 0058).
        if c.generating() && !c.steering() {
            counted += 1;
        }
        // The "one more command?" choice is inside the command's span, and so is what the command draws
        // while it runs, so deleting the span deletes the whole command.
        let Some((command, response)) = c.span(|c| {
            if !at_least && !more(c, 9) {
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
            take_output(sut);
            return Outcome::Fail(v);
        }
        // What was written after the step's response, until the next step starts, is the step's.
        take_output(sut);
    }
    let outcome = match timing::time("case.finish", || machine.finish(sut, &mut model)) {
        Ok(()) => Outcome::Pass,
        Err(v) => Outcome::Fail(v),
    };
    // What the last step's processes wrote while the test case finished is the last step's.
    if let Some(last) = output.as_mut().and_then(|o| o.last_mut()) {
        last.extend(machine.output(sut));
    }
    outcome
}

/// Drops the SUT it holds as phase `case.tear-down` (`timing`).
struct TornDown<S>(Option<S>);

impl<S> Drop for TornDown<S> {
    fn drop(&mut self) {
        let sut = self.0.take();
        timing::time("case.tear-down", || drop(sut));
    }
}
