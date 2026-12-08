//! The plain-text result of a run, on standard output. Its content and a machine-readable form are for the
//! failure-report decision; this is the minimum ADR 0014 asks for until then.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use pbt_dsl::Call;
use pbt_runtime::stateful::{Report, Written};
use pbt_runtime::{Failure, Kind, RunResult};

use crate::Setup;

/// `start` is the instant every test case starts at, for a specification that uses time (ADR 0020).
/// `reached` is how many test cases applied each rule, shown after a run that passes (ADR 0056).
/// `output_dir` is where all of each process's output was written, after a failure (ADR 0079).
pub fn render(
    service: &str,
    report: &Report<Call>,
    seed: u64,
    start: Option<&str>,
    setup: &Setup,
    reached: &str,
    output_dir: Option<&Path>,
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
    if let Some(dir) = output_dir {
        let _ = writeln!(out, "  All of each service's output: {}", dir.display());
    }
    out
}

/// The most lines of a process's output shown under a step (ADR 0079).
const SHOWN_LINES: usize = 20;

/// Writes all of each process's output in the reported case to a file of its own, in a new directory
/// named after the specification and the seed, and returns the directory (ADR 0079). `None` when there is
/// no output, or it could not be written.
pub fn write_output(service: &str, seed: u64, report: &Report<Call>) -> Option<PathBuf> {
    if report.output.iter().all(Vec::is_empty) {
        return None;
    }
    let name: String = service
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let dir = std::env::temp_dir().join(format!("pbt-output-{name}-{seed}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).ok()?;
    let mut files: Vec<(String, String)> = Vec::new();
    for (i, segment) in report.output.iter().enumerate() {
        for w in segment {
            let file = match files.iter_mut().find(|(p, _)| *p == w.process) {
                Some((_, file)) => file,
                None => {
                    files.push((w.process.clone(), String::new()));
                    &mut files.last_mut().expect("just pushed").1
                }
            };
            let _ = writeln!(file, "── {} ──", stretch(report, i));
            if w.lost > 0 {
                let _ = writeln!(
                    file,
                    "({} bytes written before these were not kept)",
                    w.lost
                );
            }
            file.push_str(&w.text);
            if !w.text.ends_with('\n') {
                file.push('\n');
            }
        }
    }
    for (process, text) in files {
        std::fs::write(dir.join(format!("{process}.log")), text).ok()?;
    }
    Some(dir)
}

/// What the `i`th stretch of a case's output is: before the first step, or a step.
fn stretch(report: &Report<Call>, i: usize) -> String {
    match i.checked_sub(1).and_then(|s| report.steps.get(s)) {
        None if i == 0 => "while starting".to_string(),
        None => format!("step {i}"),
        Some(call) => format!("step {i}: {}", describe(call)),
    }
}

/// The last `SHOWN_LINES` lines of what each process wrote over a stretch of the case, under it.
fn written(out: &mut String, segment: &[Written], indent: &str, name_width: usize) {
    for w in segment {
        let lines: Vec<&str> = w.text.lines().collect();
        let hidden = lines.len().saturating_sub(SHOWN_LINES);
        let process = &w.process;
        if w.lost > 0 {
            let _ = writeln!(
                out,
                "{indent}{process:<name_width$} │ ({} bytes written before these were not kept)",
                w.lost
            );
        }
        if hidden > 0 {
            let _ = writeln!(
                out,
                "{indent}{process:<name_width$} │ ({hidden} earlier lines not shown)"
            );
        }
        for line in &lines[hidden..] {
            let _ = writeln!(out, "{indent}{process:<name_width$} │ {line}");
        }
    }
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
    // What the processes wrote, under the stretch of the case they wrote it in (ADR 0079).
    let output_indent = " ".repeat(width + 4);
    let name_width = report
        .output
        .iter()
        .flatten()
        .map(|w| w.process.chars().count())
        .max()
        .unwrap_or(0);
    let output_of = |i: usize| report.output.get(i).map_or(&[][..], Vec::as_slice);
    if !output_of(0).is_empty() {
        let _ = writeln!(out, "  while starting");
        written(out, output_of(0), &output_indent, name_width);
    }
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
        written(out, output_of(i + 1), &output_indent, name_width);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A step shows the last `SHOWN_LINES` lines a process wrote, after saying how many it leaves out and
    /// how much was not kept.
    #[test]
    fn a_step_shows_the_last_lines_written() {
        let text: String = (1..=25).map(|i| format!("line {i}\n")).collect();
        let segment = [
            Written {
                process: "api".into(),
                text,
                lost: 70,
            },
            Written {
                process: "worker".into(),
                text: "done\n".into(),
                lost: 0,
            },
        ];
        let mut out = String::new();
        written(&mut out, &segment, "  ", 6);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2 + SHOWN_LINES + 1);
        assert_eq!(
            lines[0],
            "  api    │ (70 bytes written before these were not kept)"
        );
        assert_eq!(lines[1], "  api    │ (5 earlier lines not shown)");
        assert_eq!(lines[2], "  api    │ line 6");
        assert_eq!(lines[SHOWN_LINES + 1], "  api    │ line 25");
        assert_eq!(lines[SHOWN_LINES + 2], "  worker │ done");
    }
}
