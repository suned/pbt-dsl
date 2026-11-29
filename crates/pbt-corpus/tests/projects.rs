//! Acceptance test for `corpus/projects` (ADR 0004), driven by its specification `projects.pbt` (ADR 0033),
//! with the SUT as a plain process: the correct version raises no violation across many seeds, and every
//! planted bug is caught with the expected kind and shrunk to no larger than its known minimal case.
//! Metrics are printed; run with `--nocapture` to see them.
//!
//! Budgets can be raised with `PBT_CASES` (test cases per run) and `PBT_SEEDS` (runs of the correct
//! version).

mod common;

use common::{Mode, PROJECTS};
use pbt_corpus::expected::{Manifest, entry_dir};

#[test]
fn manifest_lists_exactly_the_tested_variants() {
    let manifest = Manifest::load(&entry_dir("projects"));
    let names: Vec<&str> = manifest.variants.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "alias-cache",
            "anonymous-viewer",
            "assignee-email-leak",
            "correct",
            "error-code",
            "orphan-tasks",
            "stale-payload",
        ]
    );
}

#[test]
fn correct() {
    common::assert_no_violation(&PROJECTS, Mode::Process, "correct", 5, 100);
}

#[test]
fn alias_cache() {
    common::assert_caught(&PROJECTS, Mode::Process, "alias-cache", 500);
}

#[test]
fn anonymous_viewer() {
    common::assert_caught(&PROJECTS, Mode::Process, "anonymous-viewer", 500);
}

// Found in the first test case, from a path the search of the model found (ADR 0058), it stops shrinking at
// three steps where two suffice: another viewer creates the project and assigns the first, who must have
// asked who they are first. Shrinking would have to swap the two viewers in one edit.
#[test]
fn assignee_email_leak() {
    common::assert_caught_unshrunk(&PROJECTS, Mode::Process, "assignee-email-leak", 500);
}

#[test]
fn error_code() {
    common::assert_caught(&PROJECTS, Mode::Process, "error-code", 500);
}

/// Needs four actions in a row by one user on one project and task, which uniform generation reaches
/// rarely: seed 0 finds it after about 1,200 cases. Weighting alternatives is an open question.
#[test]
fn orphan_tasks() {
    common::assert_caught(&PROJECTS, Mode::Process, "orphan-tasks", 1500);
}

#[test]
fn stale_payload() {
    common::assert_caught(&PROJECTS, Mode::Process, "stale-payload", 500);
}
