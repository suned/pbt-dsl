//! Searching the model for a path to each rule (ADR 0058), against an in-memory fake: a rule at the end of
//! a journey is reached in the first test cases, and a rule no sequence reaches is reported as such.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{Fake, Handler};
use pbt_dsl::Spec;
use pbt_runtime::stateful;
use pbt_runtime::{Config, RunResult};

/// Each person joins, then climbs one level at a time; the top is four levels up. Beside the journey are
/// actions that lead nowhere, which a random draw picks as often.
const LADDER: &str = r#"
service ladder {
  image = "python:3.12-alpine@sha256:5789aa194f757888f41fa3d48e14b6feaa1b57c0af0b56fcb1372d6474d3bff0"
  command = ["true"]

  platform server {
    port api = 8080
  }
}

state levels = empty map

random people = "ada" or "bob" or "cy" or "dee"
random words = text matching /[a-z]{1,8}/

action join(person from people) {
  do http POST "/join/{person}" to ladder.api
  when person in levels -> expect response with status 409
  otherwise             -> {
    expect response with status 200
    afterwards levels[person] becomes 0
  }
}

action climb(person from one of levels) {
  do http POST "/climb/{person}" to ladder.api
  when levels[person] == 99 -> expect response with status 200, body "never"
  when levels[person] == 4  -> expect response with status 200, body "top"
  otherwise                 -> {
    expect response with status 200, body ""
    afterwards levels[person] becomes levels[person] + 1
  }
}

action look(word from words) {
  do http GET "/look/{word}" to ladder.api
  expect response with status 404
}

action shout(word from words) {
  do http POST "/shout/{word}" to ladder.api
  expect response with status 404
}

action wave(person from people) {
  do http POST "/wave/{person}" to ladder.api
  expect response with status 404
}
"#;

/// The ladder. With `bug`, the top answers wrongly.
#[derive(Clone, Default)]
struct Ladder {
    levels: Arc<Mutex<BTreeMap<String, u32>>>,
    bug: bool,
}

impl Handler for Ladder {
    fn respond(&self, _method: &str, path: &str, _body: &str) -> (u16, String) {
        let mut levels = self.levels.lock().unwrap();
        if let Some(person) = path.strip_prefix("/join/") {
            if levels.contains_key(person) {
                return (409, String::new());
            }
            levels.insert(person.to_string(), 0);
            return (200, String::new());
        }
        if let Some(person) = path.strip_prefix("/climb/") {
            let level = levels.get_mut(person).expect("a person who joined");
            if *level == 4 {
                let body = if self.bug { "bottom" } else { "top" };
                return (200, body.to_string());
            }
            *level += 1;
            return (200, String::new());
        }
        (404, String::new())
    }
}

fn run(spec: &Spec, bug: bool, seed: u64, cases: usize) -> stateful::Report<pbt_dsl::Call> {
    let config = Config {
        seed,
        max_cases: cases,
        ..Config::default()
    };
    stateful::check(
        spec,
        || {
            spec.ports(Box::new(Fake(Ladder {
                bug,
                ..Ladder::default()
            })))
        },
        &config,
        20,
    )
}

/// The top needs one person to join and climb four times, six steps among five actions. The path the
/// search finds is replayed in the first test case.
#[test]
fn a_rule_at_the_end_of_a_journey_is_reached_in_the_first_test_cases() {
    for seed in 0..5 {
        let spec = Spec::parse("ladder.pbt", LADDER).unwrap();
        let report = run(&spec, true, seed, 100);
        let RunResult::Failed(f) = &report.result else {
            panic!("seed {seed}: {:#?}", report.result);
        };
        assert!(f.cases_to_detect <= 2, "seed {seed}: {f:#?}");
        // It shrinks to the journey, as any failure does.
        let actions: Vec<&str> = report.steps.iter().map(|c| c.action.as_str()).collect();
        assert_eq!(
            actions,
            ["join", "climb", "climb", "climb", "climb", "climb"],
            "seed {seed}"
        );
    }
}

/// A rule the search finds no path to is marked in the report, beside the count of a rule no test case
/// happened to reach, and the report says what the search found.
#[test]
fn a_rule_no_sequence_reaches_is_reported() {
    let spec = Spec::parse("ladder.pbt", LADDER).unwrap();
    let report = run(&spec, false, 0, 30);
    assert!(
        matches!(report.result, RunResult::Passed { .. }),
        "{:#?}",
        report.result
    );
    let reached = spec.reached();
    assert!(
        reached.contains(
            "(a search of the model found a path to 7 of the specification's 8 rules in "
        ),
        "{reached}"
    );
    let never = reached
        .lines()
        .find(|l| l.contains("levels[person] == 99"))
        .expect("the dead rule");
    assert_eq!(
        never.trim_start(),
        "0  when levels[person] == 99  (no path in the model)",
        "{reached}"
    );
    let top = reached
        .lines()
        .find(|l| l.contains("levels[person] == 4"))
        .expect("the top");
    assert!(!top.contains("(no path"), "{reached}");
    assert!(!top.trim_start().starts_with("0 "), "{reached}");
}
