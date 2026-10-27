//! Drawing values for `random` definitions, through the runtime's choices (ADR 0008).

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
}

/// Draws a value from `alts`. `earlier[i]` holds the values drawn from definition `i` so far in this test
/// case. Alternatives that cannot produce a value yet are skipped; among the rest, the first is simplest.
pub fn draw(alts: &[Alt], earlier: &[Vec<Value>], c: &mut Choices) -> Value {
    let ready: Vec<&Alt> = alts
        .iter()
        .filter(|a| !matches!(a, Alt::Earlier(i) if earlier[*i].is_empty()))
        .collect();
    let alt = match ready.len() {
        0 => unreachable!("the checker requires an alternative that is always ready"),
        1 => ready[0],
        _ => *pick(c, &ready),
    };
    match alt {
        Alt::Earlier(i) => pick(c, &earlier[*i]).clone(),
        Alt::Text => Value::Text(string(c, TEXT_ALPHABET, 0, TEXT_MAX, 3)),
        Alt::Matching(node) => {
            let mut s = String::new();
            pattern::generate(node, c, &mut s);
            Value::Text(s)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_is_skipped_until_something_was_drawn() {
        let alts = [Alt::Earlier(0), Alt::Text];
        let mut c = Choices::replay(&[]);
        assert_eq!(draw(&alts, &[vec![]], &mut c), Value::Text(String::new()));
        // Nothing was drawn to choose between the alternatives.
        assert_eq!(c.drawn(), &[0]);

        let earlier = [vec![Value::Text("k".into())]];
        let mut c = Choices::replay(&[]);
        assert_eq!(draw(&alts, &earlier, &mut c), Value::Text("k".into()));
    }
}
