//! Acceptance test for `corpus/notices` with each of its functions and services in a microVM of its own
//! (ADR 0048, 0049): Lambda functions behind an imitated API Gateway's REST API, with a Cognito authorizer,
//! and WebSocket API, with the Management API; a publisher fed by an imitated SQS queue; and tokens of an
//! imitated Cognito user pool at AWS's own address, served over TLS, whose keys `socket` fetches to check
//! tokens itself.
//!
//! Ignored by default, because it needs the VM driver and the guest image. Run it
//! with `devbox run test-vm`. Budgets can be raised with `PBT_CASES` and `PBT_SEEDS`.
#![cfg(any(target_os = "macos", target_os = "linux"))]

mod common;

use common::{Mode, NOTICES};

#[test]
#[ignore]
fn correct() {
    common::assert_no_violation(&NOTICES, Mode::Vm, "correct", 1, 60);
}

#[test]
#[ignore]
fn claim_types() {
    common::assert_caught(&NOTICES, Mode::Vm, "claim-types", 300);
}

#[test]
#[ignore]
fn status_left_out() {
    common::assert_caught(&NOTICES, Mode::Vm, "status-left-out", 300);
}

#[test]
#[ignore]
fn ack_in_response() {
    common::assert_caught(&NOTICES, Mode::Vm, "ack-in-response", 300);
}

#[test]
#[ignore]
fn stale_stops_fanout() {
    common::assert_caught(&NOTICES, Mode::Vm, "stale-stops-fanout", 1000);
}

// A forged token's defect is one of six, and a subscription with it one action among many, so the forged
// tokens' bugs are found after some 400 to 500 cases with seed 0.
#[test]
#[ignore]
fn signature_unchecked() {
    common::assert_caught(&NOTICES, Mode::Vm, "signature-unchecked", 1500);
}

#[test]
#[ignore]
fn alg_from_header() {
    common::assert_caught(&NOTICES, Mode::Vm, "alg-from-header", 1500);
}

#[test]
#[ignore]
fn issuer_prefix() {
    common::assert_caught(&NOTICES, Mode::Vm, "issuer-prefix", 1500);
}

#[test]
#[ignore]
fn any_client() {
    common::assert_caught(&NOTICES, Mode::Vm, "any-client", 500);
}
