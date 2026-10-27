//! Small generators. Each one maps smaller choices to simpler values (ADR 0008).

use crate::choices::Choices;

/// An integer in `[lo, hi]`. `lo` is the simplest value.
pub fn int_in(c: &mut Choices, lo: u64, hi: u64) -> u64 {
    assert!(lo <= hi, "empty range {lo}..={hi}");
    lo + c.draw(hi - lo)
}

/// An item from a non-empty slice. Earlier items are simpler.
pub fn pick<'a, T>(c: &mut Choices, items: &'a [T]) -> &'a T {
    assert!(!items.is_empty(), "pick from an empty slice");
    &items[c.draw(items.len() as u64 - 1) as usize]
}

/// Whether a collection gets one more element. It continues with probability `odds / (odds + 1)`, and a
/// choice of 0 stops it.
pub fn more(c: &mut Choices, odds: u64) -> bool {
    c.draw(odds) != 0
}

/// A list of `min..=max` elements. Each element is drawn inside its own span.
pub fn list<T>(
    c: &mut Choices,
    min: usize,
    max: usize,
    odds: u64,
    mut element: impl FnMut(&mut Choices) -> T,
) -> Vec<T> {
    c.span(|c| {
        let mut items = Vec::new();
        while items.len() < max && (items.len() < min || more(c, odds)) {
            items.push(c.span(&mut element));
        }
        items
    })
}

/// A string of `min..=max` characters from `alphabet`. Earlier characters are simpler.
pub fn string(c: &mut Choices, alphabet: &[char], min: usize, max: usize, odds: u64) -> String {
    list(c, min, max, odds, |c| *pick(c, alphabet))
        .into_iter()
        .collect()
}
