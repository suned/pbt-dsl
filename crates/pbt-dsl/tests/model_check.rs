//! Checking the model alone for invariants it breaks (ADR 0078): a mistake in the specification, found
//! before any service runs, with every seed. A run does not check them.

use std::path::Path;

use pbt_dsl::Spec;

const ACCOUNTS: &str = include_str!("../../../corpus/accounts/accounts.pbt");
const SESSIONS: &str = include_str!("../../../corpus/sessions/sessions.pbt");
const LOYALTY: &str = include_str!("../../../corpus/loyalty/loyalty.pbt");

const SEEDS: u64 = 20;
/// Sequences each search draws, at most.
const SEQUENCES: usize = 2_000;

fn check(src: &str, seed: u64) -> Option<pbt_dsl::ModelBreak> {
    let spec = Spec::parse_in("spec.pbt", src, Path::new("../../corpus")).expect("parses");
    spec.check_model(seed, SEQUENCES)
}

#[test]
fn no_corpus_specification_breaks_its_invariants() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus");
    let mut paths = Vec::new();
    let mut dirs = vec![root];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).expect("corpus") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "pbt") {
                paths.push(path);
            }
        }
    }
    assert!(paths.len() > 10);
    // The specifications are searched side by side. Twenty seeds of 20,000 sequences each found none when
    // ADR 0078 was measured; one seed of fewer is checked here.
    std::thread::scope(|s| {
        for path in &paths {
            s.spawn(move || {
                let spec = Spec::load(path).expect("loads");
                let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    spec.check_model(0, SEQUENCES)
                }))
                .unwrap_or_else(|_| panic!("{} panicked", path.display()));
                assert_eq!(found, None, "{}", path.display());
            });
        }
    });
}

#[test]
fn a_transfer_that_forgets_its_source_breaks_an_invariant_in_the_model() {
    let line = "    afterwards balances[source] becomes balances[source] - amount\n";
    assert!(ACCOUNTS.contains(line));
    let without = ACCOUNTS.replacen(line, "", 1);
    for seed in 0..SEEDS {
        let b = check(&without, seed).expect("found");
        assert_eq!(b.invariant, "balances_add_up");
        assert_eq!(
            b.expected,
            "sum(balances[id] for each id in balances) == net"
        );
        assert!(b.steps.len() <= 5, "{:?}", b.steps);
        assert!(
            b.steps.last().unwrap().starts_with("transfer "),
            "{:?}",
            b.steps
        );
        assert!(b.observed.starts_with("after `transfer`, balances is "));
    }
}

#[test]
fn a_refresh_that_extends_from_the_old_expiry_breaks_the_invariant_in_the_model() {
    let line = "    afterwards expiry[token] becomes now + lifetime[token]\n";
    assert!(SESSIONS.contains(line));
    let wrong = SESSIONS.replacen(
        line,
        "    afterwards expiry[token] becomes expiry[token] + lifetime[token]\n",
        1,
    );
    for seed in 0..SEEDS {
        let b = check(&wrong, seed).expect("found");
        assert_eq!(b.invariant, "within_lifetime");
        assert_eq!(b.steps.len(), 2, "{:?}", b.steps);
        assert!(b.steps[0].starts_with("create "), "{:?}", b.steps);
        assert!(b.steps[1].starts_with("refresh "), "{:?}", b.steps);
    }
}

#[test]
fn a_place_that_puts_the_wrong_event_breaks_an_invariant_over_the_bus_in_the_model() {
    // The invariant reads what is on the bus, which only the lines that put it change.
    let line = "        detail_type \"ParcelDispatched\",\n        detail {\"order\": id, \"parcel\": p}\n";
    assert!(LOYALTY.contains(line));
    let wrong = LOYALTY.replacen(
        line,
        "        detail_type \"ParcelShipped\",\n        detail {\"order\": id, \"parcel\": p}\n",
        1,
    );
    for seed in 0..SEEDS {
        let spec = Spec::parse_in("loyalty.pbt", &wrong, Path::new("../../corpus/loyalty"))
            .expect("parses");
        let b = spec.check_model(seed, SEQUENCES).expect("found");
        assert_eq!(b.invariant, "parcels_published");
        assert_eq!(b.steps.len(), 1, "{:?}", b.steps);
        assert!(b.steps[0].starts_with("place "), "{:?}", b.steps);
    }
}
