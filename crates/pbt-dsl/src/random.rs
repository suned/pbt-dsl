//! Drawing values for `random` definitions, through the runtime's choices (ADR 0008).

use std::collections::BTreeMap;

use pbt_runtime::Choices;
use pbt_runtime::generate::{pick, string};

use crate::pattern::{self, Node};
use crate::value::Value;

/// The characters `text` draws from, simplest first: digits, letters, space and ASCII punctuation, then a
/// few multi-byte characters so that UTF-8 handling is exercised. No control characters.
pub const TEXT_ALPHABET: &[char] = &[
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i',
    'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', 'A', 'B',
    'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U',
    'V', 'W', 'X', 'Y', 'Z', ' ', '!', '"', '#', '$', '%', '&', '\'', '(', ')', '*', '+', ',', '-',
    '.', '/', ':', ';', '<', '=', '>', '?', '@', '[', '\\', ']', '^', '_', '`', '{', '|', '}', '~',
    'é', 'ß', '中', '😀',
];

/// The longest text `text` draws.
const TEXT_MAX: usize = 32;

/// One alternative of a checked `random` definition.
#[derive(Debug, Clone)]
pub enum Alt {
    /// A value drawn earlier from the `random` definition with this index.
    Earlier(usize),
    Text,
    Matching(Node),
    /// `integer between lo and hi`, both included.
    Integer(i64, i64),
    /// `duration between lo and hi`, both included, in milliseconds: whole multiples of `step`, the smallest
    /// unit written in the bounds (ADR 0020).
    Duration {
        lo: i64,
        hi: i64,
        step: i64,
    },
    /// `one of` the state with this name: an element of a set or a key of a map.
    OneOf(String),
}

/// What the alternatives can draw from: the values drawn so far from each `random` definition (`earlier[i]`
/// for definition `i`) in this test case, and the model's state.
pub struct Sources<'a> {
    pub earlier: &'a [Vec<Value>],
    pub state: &'a BTreeMap<String, Value>,
}

impl Sources<'_> {
    /// What `one of` the state `name` draws from, in sorted order.
    fn members(&self, name: &str) -> Vec<&Value> {
        match &self.state[name] {
            Value::Map(m) => m.keys().collect(),
            Value::Set(s) => s.iter().collect(),
            other => unreachable!("checked: `one of` {other}"),
        }
    }

    fn ready(&self, alt: &Alt) -> bool {
        match alt {
            Alt::Earlier(i) => !self.earlier[*i].is_empty(),
            Alt::OneOf(name) => !self.members(name).is_empty(),
            Alt::Text | Alt::Matching(_) | Alt::Integer(..) | Alt::Duration { .. } => true,
        }
    }
}

/// Whether `alts` can produce a value now.
pub fn ready(alts: &[Alt], sources: &Sources) -> bool {
    alts.iter().any(|a| sources.ready(a))
}

/// Draws a value from `alts`, which must be `ready`; the first alternative is simplest. An alternative that
/// cannot produce a value yet gives way to the next one that can. The choice of alternative is drawn even
/// then, so that a test case draws the same number of choices whatever the state, and deleting a step while
/// shrinking does not shift the choices of the steps after it.
pub fn draw(alts: &[Alt], sources: &Sources, c: &mut Choices) -> Value {
    let first = if alts.len() > 1 {
        c.draw(alts.len() as u64 - 1) as usize
    } else {
        0
    };
    let alt = (0..alts.len())
        .map(|i| &alts[(first + i) % alts.len()])
        .find(|a| sources.ready(a))
        .expect("only actions whose arguments are ready are chosen");
    match alt {
        Alt::Earlier(i) => pick(c, &sources.earlier[*i]).clone(),
        Alt::OneOf(name) => (*pick(c, &sources.members(name))).clone(),
        Alt::Integer(lo, hi) => Value::Num(integer(c, *lo, *hi)),
        Alt::Duration { lo, hi, step } => Value::Duration(integer(c, lo / step, hi / step) * step),
        Alt::Text => Value::Text(string(c, TEXT_ALPHABET, 0, TEXT_MAX, 3)),
        Alt::Matching(node) => {
            let mut s = String::new();
            pattern::generate(node, c, &mut s);
            Value::Text(s)
        }
    }
}

/// An integer in `lo..=hi`. One time in four it is a boundary value (ADR 0018): the value closest to 0, the
/// two ends of the range, or the values next to the ends. Otherwise any value in the range, where smaller
/// choices give values closer to 0: 0, 1, -1, 2, -2, … while both signs are in range, then the rest of the
/// longer side. A first choice of 0 means "any value", so shrinking prefers it.
fn integer(c: &mut Choices, lo: i64, hi: i64) -> i64 {
    if c.draw(3) == 3 {
        let boundaries = boundaries(lo, hi);
        return boundaries[c.draw(boundaries.len() as u64 - 1) as usize];
    }
    let span = (i128::from(hi) - i128::from(lo)) as u64;
    let n = i128::from(c.draw(span));
    let (lo, hi) = (i128::from(lo), i128::from(hi));
    let v = if lo >= 0 {
        lo + n
    } else if hi <= 0 {
        hi - n
    } else {
        let both = hi.min(-lo);
        if n <= 2 * both {
            let i = (n + 1) / 2;
            if n % 2 == 1 { i } else { -i }
        } else if hi > both {
            n - both
        } else {
            both - n
        }
    };
    v as i64
}

/// The boundary values of `lo..=hi`, simplest first, without repeats.
fn boundaries(lo: i64, hi: i64) -> Vec<i64> {
    let mut out = Vec::new();
    for v in [
        0.clamp(lo, hi),
        lo,
        hi,
        lo.saturating_add(1).min(hi),
        hi.saturating_sub(1).max(lo),
    ] {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_state() -> BTreeMap<String, Value> {
        BTreeMap::new()
    }

    #[test]
    fn earlier_is_skipped_until_something_was_drawn() {
        let alts = [Alt::Earlier(0), Alt::Text];
        let state = no_state();
        let none = [vec![]];
        let sources = Sources {
            earlier: &none,
            state: &state,
        };
        // The choice of alternative is drawn, and the ready one is used.
        let mut c = Choices::replay(&[0]);
        assert_eq!(draw(&alts, &sources, &mut c), Value::Text(String::new()));
        assert_eq!(c.drawn(), &[0, 0]);

        let earlier = [vec![Value::Text("k".into())]];
        let sources = Sources {
            earlier: &earlier,
            state: &state,
        };
        let mut c = Choices::replay(&[]);
        assert_eq!(draw(&alts, &sources, &mut c), Value::Text("k".into()));
    }

    #[test]
    fn integers_start_near_zero() {
        // A first choice of 0: any value in the range.
        let values = |lo, hi| {
            (0..=(hi - lo) as u64)
                .map(|n| integer(&mut Choices::replay(&[0, n]), lo, hi))
                .collect::<Vec<_>>()
        };
        assert_eq!(values(-2, 3), [0, 1, -1, 2, -2, 3]);
        assert_eq!(values(-3, 1), [0, 1, -1, -2, -3]);
        assert_eq!(values(5, 7), [5, 6, 7]);
        assert_eq!(values(-7, -5), [-5, -6, -7]);
        assert_eq!(values(i64::MIN, i64::MIN), [i64::MIN]);
    }

    #[test]
    fn integers_are_boundary_values_one_time_in_four() {
        // A first choice of 3: a boundary value, simplest first.
        let boundary = |n| integer(&mut Choices::replay(&[3, n]), -1000, 0);
        assert_eq!(
            (0..4).map(boundary).collect::<Vec<_>>(),
            [0, -1000, -999, -1]
        );
        assert_eq!(boundaries(1, 2000), [1, 2000, 2, 1999]);
        assert_eq!(boundaries(5, 5), [5]);
    }

    #[test]
    fn durations_are_whole_steps_with_boundary_values() {
        let alts = [Alt::Duration {
            lo: 1_000,
            hi: 86_400_000,
            step: 1_000,
        }];
        let state = no_state();
        let sources = Sources {
            earlier: &[],
            state: &state,
        };
        let draw = |choices: &[u64]| draw(&alts, &sources, &mut Choices::replay(choices));
        assert_eq!(draw(&[0, 0]), Value::Duration(1_000));
        assert_eq!(draw(&[0, 4]), Value::Duration(5_000));
        assert_eq!(draw(&[3, 1]), Value::Duration(86_400_000));
    }

    #[test]
    fn one_of_draws_from_the_state_in_sorted_order() {
        let set = Value::Set([Value::Num(3), Value::Num(1)].into());
        let state = BTreeMap::from([("s".to_string(), set)]);
        let sources = Sources {
            earlier: &[],
            state: &state,
        };
        let alts = [Alt::OneOf("s".into())];
        assert_eq!(
            draw(&alts, &sources, &mut Choices::replay(&[0])),
            Value::Num(1)
        );
        assert_eq!(
            draw(&alts, &sources, &mut Choices::replay(&[1])),
            Value::Num(3)
        );

        let state = BTreeMap::from([("s".to_string(), Value::Set(Default::default()))]);
        let sources = Sources {
            earlier: &[],
            state: &state,
        };
        assert!(!ready(&alts, &sources));
    }
}
