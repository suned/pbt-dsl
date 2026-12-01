//! Acceptance test for `corpus/attachments` with every test case in a microVM (ADR 0007, 0010), where the
//! framework observes the files the service changes and the connections it makes (ADR 0021).
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{ATTACHMENTS, Mode};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&ATTACHMENTS, Mode::Vm, "correct", 2, 50);
}

#[test]
#[ignore]
fn stray_log() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "stray-log", 300);
}

#[test]
#[ignore]
fn unescaped_key() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "unescaped-key", 300);
}

#[test]
#[ignore]
fn read_writes() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "read-writes", 300);
}

#[test]
#[ignore]
fn delete_keeps_file() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "delete-keeps-file", 300);
}

#[test]
#[ignore]
fn phone_home() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "phone-home", 300);
}

#[test]
#[ignore]
fn missing_notify() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "missing-notify", 300);
}

#[test]
#[ignore]
fn notify_unchanged() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "notify-unchanged", 300);
}

#[test]
#[ignore]
fn newline_on_disk() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "newline-on-disk", 300);
}

#[test]
#[ignore]
fn wrong_event() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "wrong-event", 300);
}

#[test]
#[ignore]
fn write_behind() {
    common::assert_caught(&ATTACHMENTS, Mode::Vm, "write-behind", 300);
}
