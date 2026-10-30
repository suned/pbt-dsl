//! The plain-text result of a run, on standard output. Its content and a machine-readable form are for the
//! failure-report decision; this is the minimum ADR 0014 asks for until then.

use std::fmt::Write;

use pbt_dsl::Call;
use pbt_runtime::stateful::Report;
use pbt_runtime::{Failure, Kind, RunResult};

use crate::Setup;

/// `start` is the instant every test case starts at, for a specification that uses time (ADR 0020).
pub fn render(
    service: &str,
    report: &Report<Call>,
    seed: u64,
    start: Option<&str>,
    setup: &Setup,
) -> String {
    let mut out = String::new();
    let start = start.map_or(String::new(), |s| format!(" · starting at {s}"));
    let footer = format!("seed {seed}{start} · {}", setup.description);
    match &report.result {
        RunResult::Passed { cases } => {
            let _ = writeln!(out, "{service}: no violation in {cases} test cases");
            let _ = writeln!(out, "  {footer}");
        }
        RunResult::Failed(f) => failure(&mut out, service, report, f, None, &footer),
        RunResult::Nondeterministic {
            failure: f,
            reproduced,
        } => failure(&mut out, service, report, f, Some(*reproduced), &footer),
    }
    out
}

fn failure(
    out: &mut String,
    service: &str,
    report: &Report<Call>,
    f: &Failure,
    reproduced: Option<usize>,
    footer: &str,
) {
    let v = &f.violation;
    let mistake = v.kind == Kind::Specification;
    if mistake {
        let _ = writeln!(
            out,
            "{service}: mistake in the specification in `{}`, found after {} test cases",
            v.check, f.cases_to_detect
        );
    } else {
        let _ = writeln!(
            out,
            "{service}: {} violation in `{}`, found after {} test cases",
            v.kind.as_str(),
            v.check,
            f.cases_to_detect
        );
    }
    if let Some(n) = reproduced {
        let _ = writeln!(
            out,
            "  It did not reproduce reliably: the shrunk case failed {n} of its confirmation replays."
        );
    }
    if f.stepped_back > 0 {
        let steps = if f.stepped_back == 1 { "step" } else { "steps" };
        let _ = writeln!(
            out,
            "  The smallest case shrinking found did not fail every time; this one, {} {steps} back along the way, does.",
            f.stepped_back
        );
    }
    let _ = writeln!(out, "  Shrunk to {} actions:", report.steps.len());
    let width = report.steps.len().to_string().len();
    for (i, call) in report.steps.iter().enumerate() {
        let args: Vec<String> = call
            .args
            .iter()
            .map(|(name, value)| format!("{name} {value}"))
            .collect();
        let _ = writeln!(
            out,
            "  {:>width$}. {}{}",
            i + 1,
            call.action,
            if args.is_empty() {
                String::new()
            } else {
                format!(" {}", args.join(", "))
            }
        );
    }
    let indent = " ".repeat(width + 4);
    if mistake {
        let _ = writeln!(out, "{indent}{}", v.observed);
    } else {
        let _ = writeln!(out, "{indent}expected: {}", v.expected);
        let _ = writeln!(out, "{indent}observed: {}", v.observed);
    }
    let _ = writeln!(out, "  {footer} · shrunk in {} attempts", f.shrink_attempts);
}
