//! The runtime's own guarantees (ADR 0004, 0008), tested with proptest rather than with the runtime itself.

use pbt_runtime::generate::{int_in, list};
use pbt_runtime::search::{self, candidates, replay, shortlex_lt};
use pbt_runtime::{Choices, Config, Failure, Kind, Outcome, RunResult, Violation};
use proptest::prelude::*;

fn fail(check: &str) -> Outcome {
    Outcome::Fail(Violation {
        kind: Kind::Response,
        check: check.into(),
        expected: String::new(),
        observed: String::new(),
    })
}

/// Fails when a list of numbers sums to more than `limit`.
fn sum_over(limit: u64) -> impl FnMut(&mut Choices) -> Outcome {
    move |c| {
        let xs = list(c, 0, 20, 3, |c| int_in(c, 0, 1000));
        if xs.iter().sum::<u64>() > limit {
            fail("sum")
        } else {
            Outcome::Pass
        }
    }
}

/// Fails when a list of small numbers has a duplicate.
fn has_duplicate(c: &mut Choices) -> Outcome {
    let xs = list(c, 0, 10, 3, |c| int_in(c, 0, 20));
    let mut sorted = xs.clone();
    sorted.sort();
    sorted.dedup();
    if sorted.len() < xs.len() {
        fail("duplicate")
    } else {
        Outcome::Pass
    }
}

/// A budget large enough that shrinking always reaches a local minimum in these tests.
fn config(seed: u64) -> Config {
    Config {
        seed,
        max_cases: 50,
        max_shrinks: 100_000,
        ..Config::default()
    }
}

fn failed(result: RunResult) -> Option<Failure> {
    match result {
        RunResult::Failed(f) => Some(f),
        RunResult::Passed { .. } => None,
        other => panic!("a deterministic test was reported as {other:?}"),
    }
}

/// Checks that `failure` replays to the same violation, and that no shrink candidate of it is a smaller
/// sequence that fails the same way.
fn assert_locally_minimal(test: &mut impl FnMut(&mut Choices) -> Outcome, failure: &Failure) {
    let (outcome, record) = replay(test, &failure.choices);
    assert_eq!(outcome, Outcome::Fail(failure.violation.clone()));
    assert_eq!(record.drawn, failure.choices);
    for candidate in candidates(&record) {
        if let (Outcome::Fail(v), r) = replay(test, &candidate) {
            assert!(
                v.check != failure.violation.check || !shortlex_lt(&r.drawn, &record.drawn),
                "{:?} shrinks further to {:?}",
                record.drawn,
                r.drawn
            );
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn draws_stay_within_their_bounds(seed: u64, bounds: Vec<u64>, recorded: Vec<u64>) {
        let mut random = Choices::random(seed);
        let mut replayed = Choices::replay(&recorded);
        for &b in &bounds {
            prop_assert!(random.draw(b) <= b);
            prop_assert!(replayed.draw(b) <= b);
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_run(seed: u64, limit in 0u64..3000) {
        prop_assert_eq!(search::run(&config(seed), sum_over(limit)), search::run(&config(seed), sum_over(limit)));
    }

    #[test]
    fn replaying_a_failure_reproduces_it(seed: u64, limit in 0u64..3000) {
        if let Some(f) = failed(search::run(&config(seed), sum_over(limit))) {
            prop_assert_eq!(replay(&mut sum_over(limit), &f.choices).0, Outcome::Fail(f.violation));
        }
    }

    #[test]
    fn shrinking_ends_in_a_local_minimum(seed: u64, limit in 0u64..3000) {
        if let Some(f) = failed(search::run(&config(seed), sum_over(limit))) {
            assert_locally_minimal(&mut sum_over(limit), &f);
        }
    }

    #[test]
    fn duplicates_shrink_to_two_zeros(seed: u64) {
        if let Some(f) = failed(search::run(&config(seed), has_duplicate)) {
            assert_locally_minimal(&mut has_duplicate, &f);
            // Two elements, both 0, each after a "more" choice of 1, then a final 0 to stop.
            prop_assert_eq!(f.choices, vec![1, 0, 1, 0, 0]);
        }
    }
}

#[test]
fn shrinking_stays_within_its_budget() {
    let budget = 5;
    let config = Config {
        max_shrinks: budget,
        ..config(1)
    };
    let f = failed(search::run(&config, sum_over(0)))
        .expect("sum_over(0) fails for any non-empty list");
    assert!(f.shrink_attempts <= budget);
}

#[test]
fn a_flaky_failure_is_reported_as_nondeterministic() {
    let mut calls = 0;
    let flaky = |c: &mut Choices| {
        c.draw(1);
        calls += 1;
        if calls % 2 == 1 {
            fail("flaky")
        } else {
            Outcome::Pass
        }
    };
    assert!(matches!(
        search::run(&Config::default(), flaky),
        RunResult::Nondeterministic { .. }
    ));
}

/// Fails when a list of large numbers has one of at least `limit`.
fn any_at_least(limit: u64) -> impl FnMut(&mut Choices) -> Outcome {
    move |c| {
        let xs = list(c, 0, 20, 3, |c| int_in(c, 0, u64::from(u32::MAX)));
        if xs.iter().any(|&x| x >= limit) {
            fail("at least")
        } else {
            Outcome::Pass
        }
    }
}

#[test]
fn a_large_value_is_lowered_by_binary_search() {
    // Halving the value and restarting every pass after each step took 234 to 461 attempts on these
    // seeds; searching for the smallest failing value before restarting takes 67 to 126.
    let limit = 1_000_000_000;
    for seed in 0..20 {
        let f = failed(search::run(&config(seed), any_at_least(limit)))
            .expect("these seeds draw a large number");
        assert_eq!(f.choices, [1, limit, 0], "seed {seed}");
        assert!(
            f.shrink_attempts <= 150,
            "seed {seed}: {} attempts",
            f.shrink_attempts
        );
    }
}

/// A failure whose threshold is noisy, as a time bound's is: a number of 100 or more always fails, and one
/// from 50 to 99 fails only every other time it is tried. Shrinking can then end below 100, where the
/// confirmation replays do not all fail, and stepping back along the shrink path finds a case of 100 or
/// more that does (ADR 0030).
#[test]
fn a_failure_at_a_noisy_threshold_steps_back_to_one_that_always_fails() {
    let mut calls = 0;
    let mut noisy = |c: &mut Choices| {
        let n = int_in(c, 0, 1000);
        calls += 1;
        if n >= 100 || (n >= 50 && calls % 2 == 0) {
            fail("slow")
        } else {
            Outcome::Pass
        }
    };
    let found = (0..20).find_map(|seed| match search::run(&config(seed), &mut noisy) {
        RunResult::Failed(f) if f.stepped_back > 0 => Some(f),
        _ => None,
    });
    let f = found.expect("some seed shrinks below the threshold and steps back");
    let (Outcome::Fail(_), _) = replay(&mut noisy, &f.choices) else {
        panic!("the reported case fails");
    };
    assert!(f.choices[0] >= 100, "{:?}", f.choices);
}

/// A test whose failure comes earlier while it is shrunk, as a service's may when its timing varies from
/// run to run: the candidate that lowers its last choice fails the same way before drawing that choice.
/// Shrinking accepts the shorter case, and must not then look for the lowered choice in it.
#[test]
fn a_failure_that_ends_before_the_lowered_choice_is_accepted() {
    let mut found: Option<(u64, u64)> = None;
    let mut prefix_seen = 0;
    let result = search::run(&config(0), |c| {
        let (a, b) = (int_in(c, 0, 1000), int_in(c, 0, 1000));
        if let Some(first) = found
            && first == (a, b)
        {
            prefix_seen += 1;
            // The first such candidate deletes the last choice; the next lowers it.
            if prefix_seen >= 2 {
                return fail("x");
            }
        }
        let last = int_in(c, 0, 1000);
        if found.is_none() && a > 0 && b > 0 && last > 0 {
            found = Some((a, b));
            return fail("x");
        }
        Outcome::Pass
    });
    let failure = failed(result).expect("caught");
    assert_eq!(failure.choices.len(), 2, "{failure:?}");
}
