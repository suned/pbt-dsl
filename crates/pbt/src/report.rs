//! The plain-text result of a run, on standard output. Its content and a machine-readable form are for the
//! failure-report decision; this is the minimum ADR 0014 asks for until then.

use std::fmt::Write;

use pbt_dsl::Call;
use pbt_runtime::stateful::Report;
use pbt_runtime::{Failure, Kind, RunResult};

use crate::Setup;

/// `start` is the instant every test case starts at, for a specification that uses time (ADR 0020).
/// `reached` is how many test cases applied each rule, shown after a run that passes (ADR 0056).
pub fn render(
    service: &str,
    report: &Report<Call>,
    seed: u64,
    start: Option<&str>,
    setup: &Setup,
    reached: &str,
) -> String {
    let mut out = String::new();
    let start = start.map_or(String::new(), |s| format!(" · starting at {s}"));
    let footer = format!("seed {seed}{start} · {}", setup.description);
    match &report.result {
        RunResult::Passed { cases } => {
            let _ = writeln!(out, "{service}: no violation in {cases} test cases");
            let _ = writeln!(out, "  {footer}");
            if !reached.is_empty() {
                out.push('\n');
                for line in reached.lines() {
                    if line.is_empty() {
                        out.push('\n');
                    } else {
                        let _ = writeln!(out, "  {line}");
                    }
                }
            }
        }
        RunResult::Failed(f) => failure(&mut out, service, report, f, None, &footer),
        RunResult::Nondeterministic {
            failure: f,
            reproduced,
        } => failure(&mut out, service, report, f, Some(*reproduced), &footer),
    }
    out
}

/// An action and its arguments, as a step of a report shows them.
fn describe(call: &Call) -> String {
    let args: Vec<String> = call
        .args
        .iter()
        .map(|(name, value)| format!("{name} {value}"))
        .collect();
    if args.is_empty() {
        call.action.clone()
    } else {
        format!("{} {}", call.action, args.join(", "))
    }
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
    } else if v.kind == Kind::Imitation {
        // Not a violation by the service: what it did is outside what the framework can imitate (ADR 0037).
        let _ = writeln!(
            out,
            "{service}: could not be tested with the {}, found after {} test cases",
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
        let mut line = describe(call);
        // A delivery shows what else came with it, and where the infrastructure departed from what it
        // usually does (ADR 0037, 0038).
        if let Some(d) = &call.delivery {
            if !d.more.is_empty() {
                let more: Vec<String> = d.more.iter().map(describe).collect();
                line.push_str(&format!(", delivered with {}", more.join(" and ")));
            }
            if !d.departures.is_empty() {
                line.push_str(&format!(" ({})", d.departures.join(", ")));
            }
        }
        // So does an operation whose choices departed, such as a forged token's defect (ADR 0049).
        if !call.departures.is_empty() {
            line.push_str(&format!(" ({})", call.departures.join(", ")));
        }
        // So does a request to a function that started a new execution environment first (ADR 0043).
        if call.new_environment {
            line.push_str(&format!(" ({})", pbt_dsl::NEW_ENVIRONMENT));
        }
        let _ = writeln!(out, "  {:>width$}. {line}", i + 1);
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
