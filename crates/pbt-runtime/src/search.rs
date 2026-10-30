//! Running test cases, shrinking failures and confirming them (ADR 0008).

use std::collections::HashMap;

use crate::choices::{Choices, Record};
use crate::rng::case_seed;

/// The kinds of violation a run can report (ADR 0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Response,
    Invariant,
    /// Something the SUT did outside its responses, such as a file it wrote (ADR 0021).
    Effect,
    /// The SUT needed more memory than its limit (ADR 0024).
    Resource,
    /// A request or an effect took longer than its bound, or than the framework waits (ADR 0024).
    Timeout,
    /// Not a violation by the SUT: the specification contradicts itself or cannot be evaluated in this
    /// test case. It is shrunk like a violation, so that the case that shows it is small.
    Specification,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Response => "response",
            Kind::Invariant => "invariant",
            Kind::Effect => "effect",
            Kind::Resource => "resource",
            Kind::Timeout => "timeout",
            Kind::Specification => "specification",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub kind: Kind,
    /// A stable name for the check that failed. Shrinking keeps a candidate only if the same check fails.
    pub check: String,
    pub expected: String,
    pub observed: String,
}

impl Violation {
    fn same_failure(&self, other: &Violation) -> bool {
        self.kind == other.kind && self.check == other.check
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail(Violation),
}

#[derive(Debug, Clone)]
pub struct Config {
    pub seed: u64,
    pub max_cases: usize,
    /// The most test cases that shrinking may run. Cached candidates do not count.
    pub max_shrinks: usize,
    /// How many times the shrunk case is replayed before it is reported.
    pub confirmations: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            seed: 0,
            max_cases: 100,
            max_shrinks: 1000,
            confirmations: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The shrunk choice sequence. Replaying it reproduces the failure.
    pub choices: Vec<u64>,
    pub violation: Violation,
    /// The number of test cases run up to and including the first failing one.
    pub cases_to_detect: usize,
    /// The number of test cases shrinking ran.
    pub shrink_attempts: usize,
    /// How many of the cases shrinking accepted had to be stepped back over to find one that fails in
    /// every confirmation replay: 0 when the shrunk case itself does (ADR 0024).
    pub stepped_back: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunResult {
    Passed {
        cases: usize,
    },
    Failed(Failure),
    /// The shrunk case failed only `reproduced` times out of the confirmation replays.
    Nondeterministic {
        failure: Failure,
        reproduced: usize,
    },
}

/// Runs random test cases until one fails or the budget is spent, then shrinks and confirms the failure.
pub fn run(config: &Config, test: impl FnMut(&mut Choices) -> Outcome) -> RunResult {
    let mut exec = Executor::new(test);
    for case in 0..config.max_cases {
        let mut choices = Choices::random(case_seed(config.seed, case as u64));
        let Outcome::Fail(violation) = (exec.test)(&mut choices) else {
            continue;
        };
        let accepted = shrink(
            &mut exec,
            choices.into_record(),
            violation,
            config.max_shrinks,
        );
        let shrink_attempts = exec.runs;
        let (record, violation) = accepted.last().expect("the failing case").clone();
        let failure = Failure {
            choices: record.drawn,
            violation,
            cases_to_detect: case + 1,
            shrink_attempts,
            stepped_back: 0,
        };
        let reproduced = confirm(&mut exec.test, &failure, config.confirmations);
        if reproduced == config.confirmations {
            return RunResult::Failed(failure);
        }
        // Shrinking pushes a failure that depends on time or memory towards its threshold, where noise
        // decides. A case it accepted earlier, a little larger, may fail every time (ADR 0024).
        for (back, (record, violation)) in accepted.iter().rev().enumerate().skip(1) {
            let candidate = Failure {
                choices: record.drawn.clone(),
                violation: violation.clone(),
                stepped_back: back,
                ..failure.clone()
            };
            if confirm(&mut exec.test, &candidate, config.confirmations) == config.confirmations {
                return RunResult::Failed(candidate);
            }
        }
        return RunResult::Nondeterministic {
            failure,
            reproduced,
        };
    }
    RunResult::Passed {
        cases: config.max_cases,
    }
}

/// How many of `times` replays of `failure`'s case fail the same way.
fn confirm(
    test: &mut impl FnMut(&mut Choices) -> Outcome,
    failure: &Failure,
    times: usize,
) -> usize {
    (0..times)
        .filter(|_| match replay(test, &failure.choices).0 {
            Outcome::Fail(v) => v.same_failure(&failure.violation),
            Outcome::Pass => false,
        })
        .count()
}

/// Runs a test case from a recorded choice sequence.
pub fn replay(
    test: &mut impl FnMut(&mut Choices) -> Outcome,
    choices: &[u64],
) -> (Outcome, Record) {
    let mut c = Choices::replay(choices);
    let outcome = test(&mut c);
    (outcome, c.into_record())
}

struct Executor<F> {
    test: F,
    cache: HashMap<Vec<u64>, (Outcome, Record)>,
    runs: usize,
}

impl<F: FnMut(&mut Choices) -> Outcome> Executor<F> {
    fn new(test: F) -> Self {
        Executor {
            test,
            cache: HashMap::new(),
            runs: 0,
        }
    }

    fn run(&mut self, choices: &[u64]) -> (Outcome, Record) {
        if let Some(hit) = self.cache.get(choices) {
            return hit.clone();
        }
        self.runs += 1;
        let result = replay(&mut self.test, choices);
        self.cache.insert(choices.to_vec(), result.clone());
        self.cache.insert(result.1.drawn.clone(), result.clone());
        result
    }
}

/// Shortlex order: shorter sequences are smaller, and equal lengths compare lexicographically.
pub fn shortlex_lt(a: &[u64], b: &[u64]) -> bool {
    a.len() < b.len() || (a.len() == b.len() && a < b)
}

/// Shrinks a failing case. Returns every case it accepted, in the order it accepted them: the failing case
/// first, the shrunk case last.
fn shrink<F: FnMut(&mut Choices) -> Outcome>(
    exec: &mut Executor<F>,
    best: Record,
    violation: Violation,
    budget: usize,
) -> Vec<(Record, Violation)> {
    let mut accepted = vec![(best, violation)];
    'improve: loop {
        let (best, violation) = accepted.last().expect("the failing case");
        for candidate in candidates(best) {
            if exec.runs >= budget {
                break 'improve;
            }
            let (outcome, record) = exec.run(&candidate);
            if let Outcome::Fail(v) = outcome
                && v.same_failure(violation)
                && shortlex_lt(&record.drawn, &best.drawn)
            {
                accepted.push((record, v));
                continue 'improve;
            }
        }
        break;
    }
    accepted
}

/// Every edit the shrinker tries on `record`, in the order it tries them. A record for which none of these
/// gives a smaller sequence that fails the same way is locally minimal.
pub fn candidates(record: &Record) -> Vec<Vec<u64>> {
    let drawn = &record.drawn;
    let mut out = Vec::new();

    // 1. Delete each span, largest first.
    let mut spans = record.spans.clone();
    spans.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in spans {
        out.push([&drawn[..s.start], &drawn[s.end..]].concat());
    }

    // 1b. Delete each span, and re-align what follows it. A later value may have been drawn differently
    // because of the deleted one (an alternative that reused an earlier value now has none to reuse), so it
    // reads a different number of choices: try inserting or removing one choice where each of the next few
    // spans starts.
    let mut by_size = record.spans.clone();
    by_size.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in &by_size {
        let deleted = [&drawn[..s.start], &drawn[s.end..]].concat();
        let mut next: Vec<usize> = record
            .spans
            .iter()
            .filter(|t| t.start >= s.end && t.start < s.end + 16)
            .map(|t| t.start - s.len())
            .collect();
        next.sort();
        next.dedup();
        for at in next.into_iter().take(4) {
            let mut inserted = deleted.clone();
            inserted.insert(at, 0);
            out.push(inserted);
            if at < deleted.len() {
                let mut removed = deleted.clone();
                removed.remove(at);
                out.push(removed);
            }
        }
    }

    // 1c. Delete a span, and give a later span the choices of a span inside the deleted one. A value that
    // reused one drawn in the deleted part (an `earlier` value) can then draw it itself.
    for s in &by_size {
        let inner: Vec<_> = record
            .spans
            .iter()
            .filter(|u| u.start >= s.start && u.end <= s.end && u.len() < s.len() && u.len() <= 8)
            .collect();
        if inner.is_empty() {
            continue;
        }
        let deleted = [&drawn[..s.start], &drawn[s.end..]].concat();
        for t in record
            .spans
            .iter()
            .filter(|t| t.start >= s.end && t.start < s.end + 32 && t.len() <= 8)
        {
            let (start, end) = (t.start - s.len(), t.end - s.len());
            for u in &inner {
                if drawn[u.start..u.end] == drawn[t.start..t.end] {
                    continue;
                }
                out.push([&deleted[..start], &drawn[u.start..u.end], &deleted[end..]].concat());
            }
        }
    }

    // 2. Delete blocks of 8, 4, 2 and 1 choices.
    for k in [8, 4, 2, 1] {
        for i in (0..drawn.len().saturating_sub(k - 1)).rev() {
            out.push([&drawn[..i], &drawn[i + k..]].concat());
        }
    }

    // 3. Lower single choices.
    for (i, &v) in drawn.iter().enumerate() {
        for lower in lowered(v) {
            let mut c = drawn.clone();
            c[i] = lower;
            out.push(c);
        }
    }

    // 4. Lower pairs of equal choices together, which keeps values that must stay equal equal.
    for i in 0..drawn.len() {
        for j in i + 1..drawn.len() {
            if drawn[i] == drawn[j] {
                for lower in lowered(drawn[i]) {
                    let mut c = drawn.clone();
                    c[i] = lower;
                    c[j] = lower;
                    out.push(c);
                }
            }
        }
    }

    out
}

/// Smaller values to try for a choice: 0, then values ever closer to `v` (v − v/2, v − v/4, …, v − 1), so
/// that repeated shrinking finds the smallest value that still fails in logarithmically many steps.
fn lowered(v: u64) -> Vec<u64> {
    let mut values = vec![0];
    let mut d = v / 2;
    while d > 0 {
        values.push(v - d);
        d /= 2;
    }
    values.push(v.saturating_sub(1));
    values.retain(|&x| x < v);
    values.dedup();
    values
}
