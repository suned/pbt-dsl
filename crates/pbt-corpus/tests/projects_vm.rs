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

#[test]
#[ignore]
fn assignee_email_leak() {
    common::assert_caught(&PROJECTS, Mode::Vm, "assignee-email-leak", 300);
}

#[test]
#[ignore]
fn error_code() {
    common::assert_caught(&PROJECTS, Mode::Vm, "error-code", 300);
}

#[test]
#[ignore]
fn orphan_tasks() {
    common::assert_caught(&PROJECTS, Mode::Vm, "orphan-tasks", 300);
}

#[test]
#[ignore]
fn stale_payload() {
    common::assert_caught(&PROJECTS, Mode::Vm, "stale-payload", 300);
}
