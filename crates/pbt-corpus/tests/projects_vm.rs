//! Acceptance test for `corpus/projects` with every test case in a microVM (ADR 0007, 0010), set up from the
//! specification's `service` block as `pbt run` does (ADR 0013).
//!
//! macOS only, and ignored by default because it needs the signed VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(target_os = "macos")]

mod common;

use common::{Mode, PROJECTS};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&PROJECTS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn alias_cache() {
    common::assert_caught(&PROJECTS, Mode::Vm, "alias-cache", 300);
}

#[test]
#[ignore]
fn anonymous_viewer() {
    common::assert_caught(&PROJECTS, Mode::Vm, "anonymous-viewer", 300);
}

// As without a VM (projects.rs), it stops shrinking at three steps where two suffice.
#[test]
#[ignore]
fn assignee_email_leak() {
    common::assert_caught_unshrunk(&PROJECTS, Mode::Vm, "assignee-email-leak", 300);
}

#[test]
#[ignore]
fn error_code() {
    common::assert_caught(&PROJECTS, Mode::Vm, "error-code", 300);
}

/// Needs four actions in a row by one user on one project and task, which uniform generation reaches
/// rarely: seed 0 finds it after about 1,200 cases. Weighting alternatives is an open question.
#[test]
#[ignore]
fn orphan_tasks() {
    common::assert_caught(&PROJECTS, Mode::Vm, "orphan-tasks", 1500);
}

#[test]
#[ignore]
fn stale_payload() {
    common::assert_caught(&PROJECTS, Mode::Vm, "stale-payload", 300);
}
