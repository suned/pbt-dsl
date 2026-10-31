//! Response headers (ADR 0032): a pattern lists the headers that must be present, names compared without
//! regard to case, and binds values with `{any …}`.

mod common;

use common::{Fake, Handler};
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, Kind, RunResult};

/// Answers every request with `ok`, which the fake sends with a `Content-Length` header and no other.
#[derive(Clone)]
struct Ok;

impl Handler for Ok {
    fn respond(&self, _: &str, _: &str, _: &str) -> (u16, String) {
        (200, "ok".into())
    }
}

fn run(expect: &str) -> RunResult {
    let src = format!(
        "service s {{\n  image = \"i\"\n  port api = 1\n}}\n\naction get() {{\n  request http GET \"/\" on api with headers {{\"Accept\": \"text/plain\"}}\n  {expect}\n}}\n"
    );
    let spec = Spec::parse("s.pbt", &src).unwrap_or_else(|e| panic!("{e}"));
    let config = Config {
        seed: 0,
        max_cases: 5,
        ..Config::default()
    };
    stateful::check(&spec, || spec.ports(Box::new(Fake(Ok))), &config, 3).result
}

#[test]
fn a_header_that_is_present_matches_whatever_its_case() {
    let result = run(r#"expect status 200, headers {"content-length": "{any n}"} where n = "2""#);
    assert!(matches!(result, RunResult::Passed { .. }), "{result:?}");
}

#[test]
fn a_header_that_is_missing_is_a_response_violation() {
    let RunResult::Failed(f) = run(r#"expect headers {"Content-Type": "text/plain"}"#) else {
        panic!("not caught")
    };
    assert_eq!(f.violation.kind, Kind::Response);
    assert_eq!(f.violation.observed, r#"headers {"content-length":"2"}"#);
}
