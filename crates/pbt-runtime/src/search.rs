//! Running test cases, shrinking failures and confirming them (ADR 0008).

use std::collections::HashMap;

use std::time::{Duration, Instant};

use crate::choices::{Choices, Record};
use crate::rng::{Rng, case_seed};
use crate::timing;

/// Mixed into a test case's seed for the choice of whether, and on which, it builds (ADR 0057).
const BUILDING: u64 = 0x6275_696c_6469_6e67;

/// The kinds of violation a run can report (ADR 0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Response,
    Invariant,
    /// Something the SUT did outside its responses, such as a file it wrote (ADR 0021).
    Effect,
    /// The SUT needed more memory than its limit (ADR 0030).
    Resource,
    /// A request or an effect took longer than its bound, or than the framework waits (ADR 0030).
    Timeout,
    /// Not a violation by the SUT: the specification contradicts itself or cannot be evaluated in this
    /// test case. It is shrunk like a violation, so that the case that shows it is small.
    Specification,
    /// Not a violation of the specification either: the SUT used imitated infrastructure outside what its
    /// imitation implements (ADR 0037).
    Imitation,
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
            Kind::Imitation => "imitation",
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
    /// every confirmation replay: 0 when the shrunk case itself does (ADR 0030).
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
    run_building(config, test, || false, &mut |_, _| None)
}

/// Runs the test case of a record again without the outermost spans at the given indexes, each later span
/// made to mean what it did, such as a stateful test case's commands replayed as the same commands; `None`
/// when the test cannot. What it drew is a candidate like any other.
pub type Rebuild<'a> = dyn FnMut(&Record, &[usize]) -> Option<(Outcome, Record)> + 'a;

/// How many runs in a row a pass fails in a round before it gives way to the next pass (ADR 0071).
const GIVE_UP: usize = 20;

/// [`run`], building on test cases that reached something new (ADR 0057): after a test case that passes,
/// `reached_new` says whether it reached something no earlier one did, and if so its choices are kept.
/// Half of the test cases after the first one kept start by replaying one of them, picked uniformly, and
/// go on at random.
pub fn run_building(
    config: &Config,
    test: impl FnMut(&mut Choices) -> Outcome,
    mut reached_new: impl FnMut() -> bool,
    rebuild: &mut Rebuild,
) -> RunResult {
    let mut exec = Executor::new(test);
    let mut kept: Vec<Vec<u64>> = Vec::new();
    let generating = timing::start("run.generate");
    for case in 0..config.max_cases {
        let seed = case_seed(config.seed, case as u64);
        // A stream of its own, so that a test case that starts afresh draws what it did before this.
        let mut building = Rng::new(seed ^ BUILDING);
        let mut choices = if !kept.is_empty() && building.up_to(1) == 1 {
            Choices::extend(&kept[building.up_to(kept.len() as u64 - 1) as usize], seed)
        } else {
            Choices::random(seed)
        };
        let outcome = (exec.test)(&mut choices);
        if outcome == Outcome::Pass && reached_new() {
            let stopped = choices.stopped;
            let mut drawn = choices.into_record().drawn;
            // Without the choice that ended it, so that a test case built on it goes on.
            if stopped {
                drawn.pop();
            }
            kept.push(drawn);
            continue;
        }
        let Outcome::Fail(violation) = outcome else {
            continue;
        };
        drop(generating);
        let shrinking = timing::start("run.shrink");
        let accepted = shrink(
            &mut exec,
            choices.into_record(),
            violation,
            config.max_shrinks,
            rebuild,
        );
        drop(shrinking);
        let _confirming = timing::start("run.confirm");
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
        // decides. A case it accepted earlier, a little larger, may fail every time (ADR 0030).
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

    /// Runs `best` rebuilt without the outermost spans at `delete`, and counts it.
    fn rebuilt(
        &mut self,
        rebuild: &mut Rebuild,
        best: &Record,
        delete: &[usize],
    ) -> Option<(Outcome, Record)> {
        let result = rebuild(best, delete)?;
        self.runs += 1;
        self.cache.insert(result.1.drawn.clone(), result.clone());
        Some(result)
    }
}

/// An edit the shrinker tries: a choice sequence, or the best case rebuilt without some of its outermost
/// spans, whose choices are known only once it has run.
enum Candidate {
    Choices(Vec<u64>),
    Rebuilt(Vec<usize>),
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
    rebuild: &mut Rebuild,
) -> Vec<(Record, Violation)> {
    let mut accepted = vec![(best, violation)];
    let mut trace = Trace::new();
    // After an improvement, the passes go on from where it was found rather than from the start, and
    // shrinking ends once a whole round of them finds nothing: a value that has been simplified is not
    // tried again before every other value has had its turn.
    let mut from = 0;
    // A pass that fails `GIVE_UP` runs in a row in a round gives way to the next pass, as Hypothesis's
    // shrinker does, which favours the passes that are working on this case. A round that then finds
    // nothing is run again without giving up, so that shrinking ends at the same local minimum as it would
    // have without (ADR 0071).
    let mut give_up = true;
    'improve: loop {
        let (best, violation) = accepted.last().expect("the failing case").clone();
        let mut failures: std::collections::HashMap<&'static str, usize> =
            std::collections::HashMap::new();
        // The case is rebuilt without runs of commands right after runs are deleted by their choices, and
        // without each command right after spans are (ADR 0068); the other edits of the choices follow.
        // Rebuilt before the deletions by choices, a deletion that happens to merge two deliveries into
        // one is never tried, and `fulfilment`'s `content-dedup` stops a step short.
        let mut all: Vec<(&'static str, Candidate)> = candidates_by_pass(&best)
            .into_iter()
            .map(|(pass, c)| (pass, Candidate::Choices(c)))
            .collect();
        let (runs, commands): (Vec<_>, Vec<_>) = rebuilt_candidates(&best)
            .into_iter()
            .map(|(pass, delete)| (pass, Candidate::Rebuilt(delete)))
            .partition(|(pass, _)| *pass == "rebuild without runs");
        let after = |all: &[(&str, Candidate)], name: &str| {
            all.iter()
                .rposition(|(pass, _)| *pass == name)
                .map_or(0, |i| i + 1)
        };
        let at = after(&all, "delete span");
        all.splice(at..at, commands);
        let at = after(&all, "delete runs");
        all.splice(at..at, runs);
        let n = all.len();
        for k in 0..n {
            let at = (from + k) % n;
            let (pass, candidate) = &all[at];
            if give_up && failures.get(pass).is_some_and(|&f| f >= GIVE_UP) {
                continue;
            }
            if exec.runs >= budget {
                break 'improve;
            }
            let runs_before = exec.runs;
            let accepts = |outcome: &Outcome, record: &Record| {
                matches!(outcome, Outcome::Fail(v) if v.same_failure(&violation))
                    && shortlex_lt(&record.drawn, &best.drawn)
            };
            let (outcome, record) = match candidate {
                Candidate::Rebuilt(delete) => {
                    let Some(result) = trace.rebuilt(exec, rebuild, pass, &best, delete, accepts)
                    else {
                        continue;
                    };
                    result
                }
                Candidate::Choices(candidate) => trace.run(exec, pass, candidate, accepts),
            };
            let candidate = match candidate {
                Candidate::Choices(c) => c.as_slice(),
                Candidate::Rebuilt(_) => &[],
            };
            let lowered = lowered_choice(&best.drawn, candidate);
            if let Outcome::Fail(v) = outcome
                && v.same_failure(&violation)
                && shortlex_lt(&record.drawn, &best.drawn)
            {
                accepted.push((record, v));
                if let Some(i) = lowered {
                    bisect(exec, &mut accepted, i, budget, &mut trace);
                }
                from = at;
                give_up = true;
                continue 'improve;
            }
            if exec.runs > runs_before {
                *failures.entry(pass).or_default() += 1;
            }
            // A lowered or zeroed value that now draws a different number of choices shifts every choice after
            // it. Keep the rest of the test case as it was instead.
            if !candidate.is_empty()
                && let Some(realigned) = realigned(&best, &record, candidate)
                && exec.runs < budget
            {
                let (outcome, record) =
                    trace.run(exec, "realign", &realigned, |outcome, record| {
                        matches!(outcome, Outcome::Fail(v) if v.same_failure(&violation))
                            && shortlex_lt(&record.drawn, &best.drawn)
                    });
                if let Outcome::Fail(v) = outcome
                    && v.same_failure(&violation)
                    && shortlex_lt(&record.drawn, &best.drawn)
                {
                    accepted.push((record, v));
                    from = at;
                    give_up = true;
                    continue 'improve;
                }
            }
        }
        if give_up && failures.values().any(|&f| f >= GIVE_UP) {
            give_up = false;
            continue 'improve;
        }
        break;
    }
    timing::shrink(trace.accepted);
    accepted
}

/// What shrinking ran, by pass, when timings are measured (`timing`).
struct Trace {
    started: Instant,
    accepted: Vec<timing::Accepted>,
}

impl Trace {
    fn new() -> Self {
        Trace {
            started: Instant::now(),
            accepted: Vec::new(),
        }
    }

    /// Runs `candidate` for pass `pass`, and counts it, with whether `accepts` accepts what it gave.
    fn run<F: FnMut(&mut Choices) -> Outcome>(
        &mut self,
        exec: &mut Executor<F>,
        pass: &'static str,
        candidate: &[u64],
        accepts: impl FnOnce(&Outcome, &Record) -> bool,
    ) -> (Outcome, Record) {
        if !timing::enabled() {
            return exec.run(candidate);
        }
        let (runs, started) = (exec.runs, Instant::now());
        let (outcome, record) = exec.run(candidate);
        let took: Duration = started.elapsed();
        let accepted = accepts(&outcome, &record);
        timing::pass(pass, exec.runs > runs, accepted, took);
        if accepted {
            self.accepted.push(timing::Accepted {
                runs: exec.runs,
                after: self.started.elapsed(),
                pass,
                choices: record.drawn.len(),
            });
        }
        (outcome, record)
    }

    /// Runs `best` rebuilt without the outermost spans at `delete`, as [`Trace::run`] runs a candidate.
    fn rebuilt<F: FnMut(&mut Choices) -> Outcome>(
        &mut self,
        exec: &mut Executor<F>,
        rebuild: &mut Rebuild,
        pass: &'static str,
        best: &Record,
        delete: &[usize],
        accepts: impl FnOnce(&Outcome, &Record) -> bool,
    ) -> Option<(Outcome, Record)> {
        if !timing::enabled() {
            return exec.rebuilt(rebuild, best, delete);
        }
        let started = Instant::now();
        let (outcome, record) = exec.rebuilt(rebuild, best, delete)?;
        let took: Duration = started.elapsed();
        let accepted = accepts(&outcome, &record);
        timing::pass(pass, true, accepted, took);
        if accepted {
            self.accepted.push(timing::Accepted {
                runs: exec.runs,
                after: self.started.elapsed(),
                pass,
                choices: record.drawn.len(),
            });
        }
        Some((outcome, record))
    }
}

/// Which outermost spans to delete, rebuilding the rest to mean what it did: runs of half of them, then
/// quarters, down to pairs, as `delete runs` deletes them, then each one.
fn rebuilt_candidates(record: &Record) -> Vec<(&'static str, Vec<usize>)> {
    let n = record.outermost().len();
    let mut out = Vec::new();
    let mut k = n / 2;
    while k >= 2 {
        for i in (0..=n - k).step_by(k) {
            out.push(("rebuild without runs", (i..i + k).collect()));
        }
        k /= 2;
    }
    for i in 0..n {
        out.push(("rebuild without span", vec![i]));
    }
    out
}

/// When `candidate` changed choices of `best` only inside one span, and running it gave `after`, in which
/// that span drew a different number of choices: the choices of `after` up to the end of the span, then
/// those of `best` after its old end. The value that was simplified keeps its new shape, and everything
/// after it keeps its old choices.
fn realigned(best: &Record, after: &Record, candidate: &[u64]) -> Option<Vec<u64>> {
    if candidate.len() != best.drawn.len() {
        return None;
    }
    let differs = |&i: &usize| candidate[i] != best.drawn[i];
    let first = (0..candidate.len()).find(differs)?;
    let last = (0..candidate.len()).rev().find(differs)?;
    let old = best
        .spans
        .iter()
        .filter(|s| s.start <= first && last < s.end)
        .min_by_key(|s| s.len())?;
    let new = after
        .spans
        .iter()
        .filter(|s| s.start == old.start && first < s.end)
        .min_by_key(|s| s.len())?;
    if new.end == old.end {
        return None;
    }
    Some([&after.drawn[..new.end], &best.drawn[old.end..]].concat())
}

/// The position of the one choice `candidate` lowers in `drawn`, if that is all it changes.
fn lowered_choice(drawn: &[u64], candidate: &[u64]) -> Option<usize> {
    if candidate.len() != drawn.len() {
        return None;
    }
    let mut changed = (0..drawn.len()).filter(|&i| candidate[i] != drawn[i]);
    match (changed.next(), changed.next()) {
        (Some(i), None) if candidate[i] < drawn[i] => Some(i),
        _ => None,
    }
}

/// Lowers choice `i` of the last accepted case, which just failed with a lowered value, to the smallest value
/// that still fails the same way, by binary search between 0 and that value, accepting every step down. Without it, every step down restarts the
/// passes of `candidates`, whose deletions cannot succeed again, so a large value such as a duration in
/// seconds costs tens of runs per halving.
fn bisect<F: FnMut(&mut Choices) -> Outcome>(
    exec: &mut Executor<F>,
    accepted: &mut Vec<(Record, Violation)>,
    i: usize,
    budget: usize,
    trace: &mut Trace,
) {
    // `lowered` tries 0 first, so 0 is known not to fail the same way, unless it is the value that failed.
    let (mut lo, mut hi) = (0, accepted.last().expect("the lowered case").0.drawn[i]);
    while hi - lo > 1 && exec.runs < budget {
        let (best, violation) = accepted.last().expect("the lowered case");
        let mid = lo + (hi - lo) / 2;
        let mut c = best.drawn.clone();
        c[i] = mid;
        let (outcome, record) = trace.run(exec, "bisect", &c, |outcome, record| {
            matches!(outcome, Outcome::Fail(v) if v.same_failure(violation))
                && shortlex_lt(&record.drawn, &best.drawn)
        });
        match outcome {
            Outcome::Fail(v)
                if v.same_failure(violation) && shortlex_lt(&record.drawn, &best.drawn) =>
            {
                // Lowering a choice may change how many choices follow it; the search goes on at `i`
                // only while the sequence keeps its shape.
                let go_on = record.drawn.len() == best.drawn.len() && record.drawn[i] == mid;
                accepted.push((record, v));
                if !go_on {
                    break;
                }
                hi = mid;
            }
            _ => lo = mid,
        }
    }
}

/// Every edit the shrinker tries on `record`, in the order it tries them. A record for which none of these
/// gives a smaller sequence that fails the same way is locally minimal.
pub fn candidates(record: &Record) -> Vec<Vec<u64>> {
    candidates_by_pass(record)
        .into_iter()
        .map(|(_, c)| c)
        .collect()
}

/// [`candidates`], each with the name of the pass that makes it.
fn candidates_by_pass(record: &Record) -> Vec<(&'static str, Vec<u64>)> {
    let drawn = &record.drawn;
    let mut out = Vec::new();

    // 0. Delete runs of consecutive outermost spans, such as a stateful test case's commands: half of them,
    // then quarters, down to pairs. A long case, such as one found by building on another (ADR 0057, 0058),
    // loses most of what it does not need in a few runs, rather than one span a run (ADR 0065).
    let outer = record.outermost();
    let mut k = outer.len() / 2;
    while k >= 2 {
        for i in (0..=outer.len() - k).step_by(k) {
            let (start, end) = (outer[i].start, outer[i + k - 1].end);
            out.push(("delete runs", [&drawn[..start], &drawn[end..]].concat()));
        }
        k /= 2;
    }

    // 1. Delete each span, largest first.
    let mut spans = record.spans.clone();
    spans.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in spans {
        out.push(("delete span", [&drawn[..s.start], &drawn[s.end..]].concat()));
    }

    // 1a. Zero each span, largest first: every choice in it becomes 0, so a structured value (an object, a
    // list, a text) becomes its simplest form in one run, rather than one choice at a time.
    let mut zeroed = record.spans.clone();
    zeroed.sort_by_key(|s| std::cmp::Reverse(s.len()));
    for s in zeroed {
        if drawn[s.start..s.end].iter().any(|&v| v != 0) {
            let mut c = drawn.clone();
            c[s.start..s.end].iter_mut().for_each(|v| *v = 0);
            out.push(("zero span", c));
        }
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
            out.push(("delete span, realign", inserted));
            if at < deleted.len() {
                let mut removed = deleted.clone();
                removed.remove(at);
                out.push(("delete span, realign", removed));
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
                out.push((
                    "delete span, move choices",
                    [&deleted[..start], &drawn[u.start..u.end], &deleted[end..]].concat(),
                ));
            }
        }
    }

    // 1d. Delete a span, and lower by one the first choice of one of the next few spans. A later value that
    // picked something an earlier step made by its position, such as a message to deliver, picks the one
    // before it once the step that made one is deleted (ADR 0065).
    for s in &by_size {
        let deleted = [&drawn[..s.start], &drawn[s.end..]].concat();
        for at in next_starts(record, s) {
            if deleted[at] > 0 {
                let mut lowered = deleted.clone();
                lowered[at] -= 1;
                out.push(("delete span, lower next", lowered));
            }
        }
    }

    // 2. Delete blocks of 8, 4, 2 and 1 choices.
    for k in [8, 4, 2, 1] {
        for i in (0..drawn.len().saturating_sub(k - 1)).rev() {
            out.push(("delete block", [&drawn[..i], &drawn[i + k..]].concat()));
        }
    }

    // 3. Lower single choices.
    for (i, &v) in drawn.iter().enumerate() {
        for lower in lowered(v) {
            let mut c = drawn.clone();
            c[i] = lower;
            out.push(("lower one", c));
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
                    out.push(("lower two equal", c));
                }
            }
        }
    }

    out
}

/// Where each of the next four spans after `s` starts, once `s` is deleted.
fn next_starts(record: &Record, s: &crate::choices::Span) -> Vec<usize> {
    let mut next: Vec<usize> = record
        .spans
        .iter()
        .filter(|t| t.start >= s.end && t.start < s.end + 16)
        .map(|t| t.start - s.len())
        .collect();
    next.sort();
    next.dedup();
    next.truncate(4);
    next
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
