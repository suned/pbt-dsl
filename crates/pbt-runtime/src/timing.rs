//! Where a run's time goes, measured only when `PBT_TIMINGS` is set: an opt-in aid for making test cases
//! and shrinking faster. Each probe adds the wall time of one named phase to a process-wide total; the
//! shrinker also counts, for each pass, its runs, the candidates it found cached and those it accepted.
//! Probes in threads that run at the same time, such as the VMs of one test case restored in parallel,
//! each add their own time, so a phase's total can exceed the wall time of what encloses it.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// The time spent in one phase.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Phase {
    pub count: u64,
    pub total: Duration,
    pub max: Duration,
}

impl Phase {
    fn add(&mut self, d: Duration) {
        self.count += 1;
        self.total += d;
        self.max = self.max.max(d);
    }
}

/// What one shrinking pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pass {
    /// Candidates run, which count against the budget.
    pub runs: u64,
    /// Candidates whose outcome was cached, which do not.
    pub cached: u64,
    /// Candidates accepted as smaller cases that fail the same way.
    pub accepted: u64,
    /// The wall time of its runs.
    pub time: Duration,
}

/// A case shrinking accepted: after how many runs and how long, by which pass, and how many choices it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Accepted {
    pub runs: usize,
    pub after: Duration,
    pub pass: &'static str,
    pub choices: usize,
}

#[derive(Debug, Default)]
struct Totals {
    phases: BTreeMap<&'static str, Phase>,
    passes: BTreeMap<&'static str, Pass>,
    /// The cases each shrink accepted, one list per shrink.
    shrinks: Vec<Vec<Accepted>>,
}

static TOTALS: Mutex<Option<Totals>> = Mutex::new(None);

/// Whether timings are measured: `PBT_TIMINGS` is set to anything but `0` or nothing.
pub fn enabled() -> bool {
    // 0: not read yet, 1: off, 2: on.
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let on = std::env::var("PBT_TIMINGS").is_ok_and(|v| !v.is_empty() && v != "0");
            STATE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
    }
}

fn with<T>(f: impl FnOnce(&mut Totals) -> T) -> T {
    let mut totals = TOTALS.lock().unwrap_or_else(|e| e.into_inner());
    f(totals.get_or_insert_with(Totals::default))
}

/// Adds `d` to phase `name`.
pub fn record(name: &'static str, d: Duration) {
    if enabled() {
        with(|t| t.phases.entry(name).or_default().add(d));
    }
}

/// Runs `f`, and adds its wall time to phase `name`.
pub fn time<T>(name: &'static str, f: impl FnOnce() -> T) -> T {
    let _timer = start(name);
    f()
}

/// [`start`], for a phase whose name is made at run time, such as one for each action of a specification.
/// Each distinct name is kept for the rest of the process, so there should be few of them.
pub fn start_named(name: impl FnOnce() -> String) -> Option<Timer> {
    if !enabled() {
        return None;
    }
    static NAMES: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());
    let name = name();
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let name = match names.get(&name) {
        Some(&kept) => kept,
        None => {
            let kept: &'static str = Box::leak(name.clone().into_boxed_str());
            names.insert(name, kept);
            kept
        }
    };
    start(name)
}

/// A timer that adds its wall time to phase `name` when dropped, or `None` when timings are not measured.
pub fn start(name: &'static str) -> Option<Timer> {
    enabled().then(|| Timer {
        name,
        started: Instant::now(),
    })
}

pub struct Timer {
    name: &'static str,
    started: Instant,
}

impl Drop for Timer {
    fn drop(&mut self) {
        record(self.name, self.started.elapsed());
    }
}

/// Counts what one candidate of shrinking pass `pass` did.
pub fn pass(pass: &'static str, ran: bool, accepted: bool, d: Duration) {
    if enabled() {
        with(|t| {
            let p = t.passes.entry(pass).or_default();
            if ran {
                p.runs += 1;
            } else {
                p.cached += 1;
            }
            p.accepted += u64::from(accepted);
            p.time += d;
        });
    }
}

/// Records the cases one shrink accepted.
pub fn shrink(accepted: Vec<Accepted>) {
    if enabled() {
        with(|t| t.shrinks.push(accepted));
    }
}

/// Every phase measured so far.
pub fn phases() -> BTreeMap<&'static str, Phase> {
    with(|t| t.phases.clone())
}

/// Forgets everything measured so far.
pub fn reset() {
    with(|t| *t = Totals::default());
}

/// What was measured since the last reset, as a table, or `None` when timings are not measured.
pub fn report() -> Option<String> {
    if !enabled() {
        return None;
    }
    let ms = |d: Duration| format!("{:.1}", d.as_secs_f64() * 1000.0);
    with(|t| {
        let mut out = String::from("timings (PBT_TIMINGS):\n");
        out.push_str(&format!(
            "  {:<28} {:>8} {:>11} {:>9} {:>9}\n",
            "phase", "count", "total ms", "mean ms", "max ms"
        ));
        for (name, p) in &t.phases {
            out.push_str(&format!(
                "  {name:<28} {:>8} {:>11} {:>9} {:>9}\n",
                p.count,
                ms(p.total),
                ms(p.total / p.count.max(1) as u32),
                ms(p.max)
            ));
        }
        if !t.passes.is_empty() {
            out.push_str(&format!(
                "  {:<28} {:>8} {:>8} {:>9} {:>11} {:>9}\n",
                "shrinking pass", "runs", "cached", "accepted", "total ms", "ms/run"
            ));
            let mut passes: Vec<_> = t.passes.iter().collect();
            passes.sort_by_key(|(_, p)| std::cmp::Reverse(p.time));
            for (name, p) in passes {
                out.push_str(&format!(
                    "  {name:<28} {:>8} {:>8} {:>9} {:>11} {:>9}\n",
                    p.runs,
                    p.cached,
                    p.accepted,
                    ms(p.time),
                    ms(p.time / p.runs.max(1) as u32)
                ));
            }
        }
        for (i, accepted) in t.shrinks.iter().enumerate() {
            let steps: Vec<String> = accepted
                .iter()
                .map(|a| {
                    format!(
                        "{}@{}/{:.1}s:{}",
                        a.choices,
                        a.runs,
                        a.after.as_secs_f64(),
                        a.pass
                    )
                })
                .collect();
            out.push_str(&format!(
                "  shrink {}: choices@runs/time:pass {}\n",
                i + 1,
                steps.join(" ")
            ));
        }
        Some(out)
    })
}
