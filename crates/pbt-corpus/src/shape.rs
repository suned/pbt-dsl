//! Comparing a shrunk case with a corpus entry's known minimal case (ADR 0006).
//!
//! The concrete strings in a minimal case are examples, so cases are compared by size and by shape, never
//! by exact strings.

use crate::expected::Step;

/// The size of a case: its number of steps and the total length of its string arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub steps: usize,
    pub chars: usize,
}

impl Size {
    pub fn of(case: &[Step]) -> Self {
        let len = |s: &Option<String>| s.as_ref().map_or(0, |s| s.chars().count());
        Size {
            steps: case.len(),
            chars: case.iter().map(|s| len(&s.key) + len(&s.value)).sum(),
        }
    }

    /// Whether this size is no larger than `other` in both dimensions.
    pub fn within(self, other: Size) -> bool {
        self.steps <= other.steps && self.chars <= other.chars
    }
}

/// Whether two cases have the same shape: the same operation in each step, the same pattern of equal keys
/// and of equal values, and no string longer than in `minimal`.
pub fn same_shape(case: &[Step], minimal: &[Step]) -> bool {
    let len = |s: &Option<String>| s.as_ref().map(|s| s.chars().count());
    case.len() == minimal.len()
        && case.iter().zip(minimal).all(|(a, b)| {
            a.op == b.op
                && a.key.is_some() == b.key.is_some()
                && a.value.is_some() == b.value.is_some()
                && len(&a.key) <= len(&b.key)
                && len(&a.value) <= len(&b.value)
        })
        && same_equalities(case, minimal, |s| &s.key)
        && same_equalities(case, minimal, |s| &s.value)
}

fn same_equalities(a: &[Step], b: &[Step], field: impl Fn(&Step) -> &Option<String>) -> bool {
    (0..a.len()).all(|i| {
        (0..a.len()).all(|j| (field(&a[i]) == field(&a[j])) == (field(&b[i]) == field(&b[j])))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(op: &str, key: Option<&str>, value: Option<&str>) -> Step {
        Step {
            op: op.into(),
            key: key.map(Into::into),
            value: value.map(Into::into),
        }
    }

    #[test]
    fn different_strings_with_the_same_pattern_have_the_same_shape() {
        let minimal = [
            step("put", Some("a"), Some("")),
            step("put", Some("a"), Some("0")),
        ];
        let case = [
            step("put", Some("x"), Some("")),
            step("put", Some("x"), Some("q")),
        ];
        assert!(same_shape(&case, &minimal));
    }

    #[test]
    fn a_different_equality_pattern_is_a_different_shape() {
        let minimal = [
            step("put", Some("a"), Some("")),
            step("get", Some("a"), None),
        ];
        let case = [
            step("put", Some("a"), Some("")),
            step("get", Some("b"), None),
        ];
        assert!(!same_shape(&case, &minimal));
    }

    #[test]
    fn size_counts_steps_and_characters() {
        let case = [step("put", Some("ab"), Some("é")), step("size", None, None)];
        assert_eq!(Size::of(&case), Size { steps: 2, chars: 3 });
    }
}
