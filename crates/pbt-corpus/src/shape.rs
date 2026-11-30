//! Comparing a shrunk case with a corpus entry's known minimal case (ADR 0006, 0066).
//!
//! The concrete values in a minimal case are examples, so cases are compared by size and by shape, never
//! by exact values. Strings count by length, integers by magnitude and lists by their elements, also inside
//! JSON arguments (ADR 0028). **References**, arguments that name
//! something the service created (such as an account), count only by which of them are equal: a minimal case
//! may name an account by the step that opened it, while a shrunk case has the id the service returned.

use serde_json::Value;

use crate::expected::Step;

/// The size of a case: its number of steps, the total length of its strings, the total magnitude of its
/// integers and the total number of elements of its lists, inside arguments other than references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub steps: usize,
    pub chars: usize,
    pub magnitude: u64,
    pub elements: usize,
}

/// Adds the size of a JSON value to `size`: its strings, integers and lists, at any depth. Field names do
/// not count.
fn measure(v: &Value, size: &mut Size) {
    match v {
        Value::String(s) => size.chars += s.chars().count(),
        Value::Number(n) => size.magnitude += n.as_i64().map_or(0, i64::unsigned_abs),
        Value::Array(items) => {
            size.elements += items.len();
            items.iter().for_each(|i| measure(i, size));
        }
        Value::Object(fields) => fields.values().for_each(|f| measure(f, size)),
        Value::Bool(_) | Value::Null => {}
    }
}

impl Size {
    pub fn of(case: &[Step], references: &[&str]) -> Self {
        let mut size = Size {
            steps: case.len(),
            chars: 0,
            magnitude: 0,
            elements: 0,
        };
        case.iter()
            .flat_map(|s| s.args.iter())
            .filter(|(name, _)| !references.contains(&name.as_str()))
            .for_each(|(_, v)| measure(v, &mut size));
        size
    }
}

/// Sizes are ordered steps first (ADR 0066): fewer steps is smaller, and on equal steps fewer list
/// elements, then fewer characters, then a smaller sum of integers.
impl Ord for Size {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let key = |s: &Size| (s.steps, s.elements, s.chars, s.magnitude);
        key(self).cmp(&key(other))
    }
}

impl PartialOrd for Size {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether two cases have the same shape: the same operation in each step, with the same arguments; the
/// same pattern of equal values for each argument and among the references; and no string longer, and no
/// integer larger, than in `minimal`.
pub fn same_shape(case: &[Step], minimal: &[Step], references: &[&str]) -> bool {
    let plain = |s: &Step| -> Vec<(String, Value)> {
        s.args
            .iter()
            .filter(|(n, _)| !references.contains(&n.as_str()))
            .map(|(n, v)| (n.clone(), v.clone()))
            .collect()
    };
    let refs = |c: &[Step]| -> Vec<Vec<Value>> {
        c.iter()
            .map(|s| {
                references
                    .iter()
                    .filter_map(|r| s.args.get(*r).cloned())
                    .collect()
            })
            .collect()
    };
    let (case_refs, minimal_refs) = (refs(case), refs(minimal));
    case.len() == minimal.len()
        && case.iter().zip(minimal).enumerate().all(|(i, (a, b))| {
            let (pa, pb) = (plain(a), plain(b));
            a.op == b.op
                && case_refs[i].len() == minimal_refs[i].len()
                && pa.len() == pb.len()
                && pa
                    .iter()
                    .zip(&pb)
                    .all(|((na, va), (nb, vb))| na == nb && no_larger(va, vb))
        })
        && same_equalities(&per_name(case, references), &per_name(minimal, references))
        && same_equalities(&[flat(&case_refs)], &[flat(&minimal_refs)])
}

/// Whether `a` is no larger than `b`: no longer as a string, no larger in magnitude as an integer, and as a
/// list or an object, of the same shape with each value no larger.
fn no_larger(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.chars().count() <= b.chars().count(),
        (Value::Number(a), Value::Number(b)) => match (a.as_i64(), b.as_i64()) {
            (Some(a), Some(b)) => a.unsigned_abs() <= b.unsigned_abs(),
            _ => false,
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() <= b.len() && a.iter().zip(b).all(|(x, y)| no_larger(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, x)| b.get(k).is_some_and(|y| no_larger(x, y)))
        }
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

/// For each argument name other than the references, its value in each step (`None` where absent).
fn per_name(case: &[Step], references: &[&str]) -> Vec<Vec<Option<Value>>> {
    let mut names: Vec<&String> = case
        .iter()
        .flat_map(|s| s.args.keys())
        .filter(|n| !references.contains(&n.as_str()))
        .collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|n| case.iter().map(|s| s.args.get(n).cloned()).collect())
        .collect()
}

fn flat(refs: &[Vec<Value>]) -> Vec<Option<Value>> {
    refs.iter().flatten().cloned().map(Some).collect()
}

/// Whether each list in `a` has the same pattern of equal elements as the list at the same place in `b`.
fn same_equalities(a: &[Vec<Option<Value>>], b: &[Vec<Option<Value>>]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.len() == y.len()
                && (0..x.len()).all(|i| (0..x.len()).all(|j| (x[i] == x[j]) == (y[i] == y[j])))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn step(op: &str, args: Value) -> Step {
        Step {
            op: op.into(),
            args: serde_json::from_value(args).unwrap(),
        }
    }

    #[test]
    fn different_strings_with_the_same_pattern_have_the_same_shape() {
        let minimal = [
            step("put", json!({"key": "a", "value": ""})),
            step("put", json!({"key": "a", "value": "0"})),
        ];
        let case = [
            step("put", json!({"key": "x", "value": ""})),
            step("put", json!({"key": "x", "value": "q"})),
        ];
        assert!(same_shape(&case, &minimal, &[]));
    }

    #[test]
    fn a_different_equality_pattern_is_a_different_shape() {
        let minimal = [
            step("put", json!({"key": "a", "value": ""})),
            step("get", json!({"key": "a"})),
        ];
        let case = [
            step("put", json!({"key": "a", "value": ""})),
            step("get", json!({"key": "b"})),
        ];
        assert!(!same_shape(&case, &minimal, &[]));
    }

    #[test]
    fn references_compare_by_equality_only() {
        let refs = ["account", "id", "from", "to"];
        let minimal = [
            step("open", json!({})),
            step("deposit", json!({"account": 1, "amount": 1})),
            step("transfer", json!({"from": 1, "to": 1, "amount": 1})),
        ];
        let case = [
            step("open", json!({})),
            step("deposit", json!({"account": 7, "amount": 1})),
            step("transfer", json!({"from": 7, "to": 7, "amount": 1})),
        ];
        assert!(same_shape(&case, &minimal, &refs));
        let other = [
            step("open", json!({})),
            step("deposit", json!({"account": 7, "amount": 1})),
            step("transfer", json!({"from": 7, "to": 8, "amount": 1})),
        ];
        assert!(!same_shape(&other, &minimal, &refs));
        // An account named by its id in one case and by its `open` step in the other.
        let by_id = [step("deposit", json!({"id": 1, "amount": 0}))];
        let by_step = [step("deposit", json!({"account": 1, "amount": 0}))];
        assert!(same_shape(&by_step, &by_id, &refs));
    }

    #[test]
    fn integers_compare_by_magnitude() {
        let minimal = [step("deposit", json!({"amount": 1000}))];
        assert!(same_shape(
            &[step("deposit", json!({"amount": -999}))],
            &minimal,
            &[]
        ));
        assert!(!same_shape(
            &[step("deposit", json!({"amount": 1001}))],
            &minimal,
            &[]
        ));
    }

    #[test]
    fn size_counts_steps_characters_and_magnitude() {
        let case = [
            step("put", json!({"key": "ab", "value": "é"})),
            step("deposit", json!({"account": 5, "amount": -3})),
        ];
        assert_eq!(
            Size::of(&case, &["account"]),
            Size {
                steps: 2,
                chars: 3,
                magnitude: 3,
                elements: 0
            }
        );
    }

    #[test]
    fn json_arguments_are_measured_inside() {
        let minimal = [step(
            "create",
            json!({"body": {"items": [{"sku": "AAA-000", "quantity": 1}], "shipping": "pickup"}}),
        )];
        assert_eq!(
            Size::of(&minimal, &[]),
            Size {
                steps: 1,
                chars: 13,
                magnitude: 1,
                elements: 1
            }
        );
        let same = [step(
            "create",
            json!({"body": {"items": [{"sku": "BBB-111", "quantity": -1}], "shipping": "abcdef"}}),
        )];
        assert!(same_shape(&same, &minimal, &[]));
        let longer = [step(
            "create",
            json!({"body": {"items": [{"sku": "AAA-000", "quantity": 1}, {"sku": "AAA-001", "quantity": 1}], "shipping": "pickup"}}),
        )];
        assert!(!same_shape(&longer, &minimal, &[]));
        assert!(Size::of(&longer, &[]) > Size::of(&minimal, &[]));
        let other_fields = [step(
            "create",
            json!({"body": {"items": [], "note": "pickup"}}),
        )];
        assert!(!same_shape(&other_fields, &minimal, &[]));
    }

    #[test]
    fn fewer_steps_is_smaller_whatever_the_other_measures() {
        // notes' first-page-only: an import of two notes in three steps, against four creates.
        let import = [
            step(
                "import",
                json!({"user": "ada", "notes": [{"id": "a"}, {"id": "b"}]}),
            ),
            step("create", json!({"user": "ada", "id": "c"})),
            step("list", json!({"user": "ada"})),
        ];
        let creates = [
            step("create", json!({"user": "ada", "id": "a"})),
            step("create", json!({"user": "ada", "id": "b"})),
            step("create", json!({"user": "ada", "id": "c"})),
            step("list", json!({"user": "ada"})),
        ];
        assert!(Size::of(&import, &[]) < Size::of(&creates, &[]));
    }

    #[test]
    fn on_equal_steps_elements_come_before_characters_and_integers() {
        let size = |steps, elements, chars, magnitude| Size {
            steps,
            chars,
            magnitude,
            elements,
        };
        assert!(size(1, 11, 30, 5) < size(1, 12, 0, 0));
        assert!(size(1, 2, 3, 100) < size(1, 2, 4, 0));
        assert!(size(1, 2, 3, 4) <= size(1, 2, 3, 4));
    }
}
