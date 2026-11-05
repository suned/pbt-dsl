//! Drawing values for `random` definitions, through the runtime's choices (ADR 0008).

use std::collections::BTreeMap;

use pbt_runtime::Choices;
use pbt_runtime::generate::{more, pick, string};

use crate::check::RandomDef;
use crate::pattern::{self, Node};
use crate::syntax::Unique;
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

/// How many times `invalid` changes a valid value before it gives up on finding an invalid one.
const INVALID_ATTEMPTS: usize = 8;

/// How many elements a unique list draws in a row that repeat one it has, before it stops.
const UNIQUE_MISSES: usize = 20;

/// One alternative of a checked `random` definition.
#[derive(Debug, Clone)]
pub enum Alt {
    /// A value drawn earlier from the `random` definition with this index.
    Earlier(usize),
    Text,
    /// Text of `lo..=hi` characters (ADR 0028).
    TextLength(usize, usize),
    /// Text matching a regular expression, and the expression as `regex` compiles it, to test membership.
    Matching(Node, regex::Regex),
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
    /// A literal, which draws itself.
    Literal(Value),
    /// As a field's value: the field is left out.
    Absent,
    /// The `random` definition with this index.
    Ref(usize),
    /// A value one change away from a value of the definition with this index, and not one of its values.
    Invalid(usize),
    /// An object: each field and its alternatives. The checker copies a spread definition's fields in, so
    /// `spread` is `None` when the specification runs.
    Object {
        spread: Option<usize>,
        fields: Vec<(String, Vec<Alt>)>,
    },
    /// A list of `lo..=hi` elements.
    List {
        element: Box<Alt>,
        unique: Option<Unique>,
        lo: usize,
        hi: usize,
    },
}

/// What the alternatives can draw from: the values drawn so far from each `random` definition (`earlier[i]`
/// for definition `i`) in this test case, the members of each set and map in the model's state (the keys
/// of a map), in the order they entered it, and the definitions, for `Ref` and `Invalid`.
pub struct Sources<'a> {
    pub earlier: &'a [Vec<Value>],
    pub members: &'a BTreeMap<String, Vec<Value>>,
    pub defs: &'a [RandomDef],
}

impl Sources<'_> {
    fn ready(&self, alt: &Alt) -> bool {
        match alt {
            Alt::Earlier(i) => self.earlier.get(*i).is_some_and(|e| !e.is_empty()),
            Alt::OneOf(name) => self.members.get(name).is_some_and(|m| !m.is_empty()),
            Alt::Ref(i) => ready(&self.defs[*i].alts, self),
            Alt::Object { fields, .. } => fields.iter().all(|(_, alts)| ready(alts, self)),
            Alt::List { element, lo, .. } => *lo == 0 || self.ready(element),
            Alt::Text
            | Alt::TextLength(..)
            | Alt::Matching(..)
            | Alt::Integer(..)
            | Alt::Duration { .. }
            | Alt::Literal(_)
            | Alt::Absent
            | Alt::Invalid(_) => true,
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
    draw_field(alts, sources, c).expect("checked: `absent` is only a field's value")
}

/// Draws from a field's alternatives: `None` when the field is left out.
fn draw_field(alts: &[Alt], sources: &Sources, c: &mut Choices) -> Option<Value> {
    let first = if alts.len() > 1 {
        c.draw(alts.len() as u64 - 1) as usize
    } else {
        0
    };
    let alt = (0..alts.len())
        .map(|i| &alts[(first + i) % alts.len()])
        .find(|a| sources.ready(a))
        .expect("only actions whose arguments are ready are chosen");
    Some(match alt {
        Alt::Earlier(i) => pick(c, &sources.earlier[*i]).clone(),
        Alt::OneOf(name) => pick(c, &sources.members[name]).clone(),
        Alt::Integer(lo, hi) => Value::Num(integer(c, *lo, *hi)),
        Alt::Duration { lo, hi, step } => Value::Duration(integer(c, lo / step, hi / step) * step),
        Alt::Text => Value::Text(string(c, TEXT_ALPHABET, 0, TEXT_MAX, 3)),
        Alt::TextLength(lo, hi) => Value::Text(
            sized(c, *lo, *hi, |c, _| Some(*pick(c, TEXT_ALPHABET)))
                .into_iter()
                .collect(),
        ),
        Alt::Matching(node, _) => {
            let mut s = String::new();
            pattern::generate(node, c, &mut s);
            Value::Text(s)
        }
        Alt::Literal(v) => v.clone(),
        Alt::Absent => return None,
        Alt::Ref(i) => draw(&sources.defs[*i].alts, sources, c),
        Alt::Invalid(i) => invalid(&sources.defs[*i].alts, sources, c),
        Alt::Object { fields, .. } => {
            let mut object = BTreeMap::new();
            for (name, alts) in fields {
                if let Some(v) = c.span(|c| draw_field(alts, sources, c)) {
                    object.insert(name.clone(), v);
                }
            }
            Value::Object(object)
        }
        Alt::List {
            element,
            unique,
            lo,
            hi,
        } => Value::List(sized(c, *lo, *hi, |c, items: &[Value]| {
            let v = draw(std::slice::from_ref(element), sources, c);
            (!repeats(unique.as_ref(), items, &v)).then_some(v)
        })),
    })
}

/// A list of `lo..=hi` elements. One time in four its length is a boundary value (ADR 0018): the ends of
/// the range and the lengths next to them. Otherwise it grows one element at a time, as `list` does, and the
/// choice to add an element is in the element's span, so that deleting the span deletes the element
/// cleanly. An element that `element` refuses (`None`) is drawn again, up to `UNIQUE_MISSES` times in a row.
fn sized<T>(
    c: &mut Choices,
    lo: usize,
    hi: usize,
    mut element: impl FnMut(&mut Choices, &[T]) -> Option<T>,
) -> Vec<T> {
    c.span(|c| {
        let target = if c.draw(3) == 3 {
            let b = boundaries(lo as i64, hi as i64);
            Some(b[c.draw(b.len() as u64 - 1) as usize] as usize)
        } else {
            None
        };
        let mut items = Vec::new();
        let mut misses = 0;
        loop {
            let drawn = c.span(|c| {
                let go_on = match target {
                    Some(n) => items.len() < n,
                    None => items.len() < hi && (items.len() < lo || more(c, 3)),
                };
                go_on.then(|| element(c, &items))
            });
            match drawn {
                None => break,
                Some(Some(v)) => {
                    items.push(v);
                    misses = 0;
                }
                Some(None) => {
                    misses += 1;
                    if misses > UNIQUE_MISSES {
                        break;
                    }
                }
            }
        }
        items
    })
}

/// Whether `v` repeats an element of `items` where `unique` forbids it.
fn repeats(unique: Option<&Unique>, items: &[Value], v: &Value) -> bool {
    match unique {
        None => false,
        Some(Unique::Whole) => items.contains(v),
        Some(Unique::By(field)) => {
            let key = |v: &Value| match v {
                Value::Object(o) => o.get(field).cloned(),
                _ => None,
            };
            key(v).is_some_and(|k| items.iter().any(|i| key(i).as_ref() == Some(&k)))
        }
    }
}

/// Whether `v` is a value that `alts` can draw. Only for definitions without `earlier`, `one of` and
/// `invalid`, which the checker ensures.
pub fn member(alts: &[Alt], v: &Value, defs: &[RandomDef]) -> bool {
    alts.iter().any(|a| member_alt(a, v, defs))
}

fn member_alt(a: &Alt, v: &Value, defs: &[RandomDef]) -> bool {
    match (a, v) {
        (Alt::Text, Value::Text(_)) => true,
        (Alt::TextLength(lo, hi), Value::Text(s)) => (*lo..=*hi).contains(&s.chars().count()),
        (Alt::Matching(_, re), Value::Text(s)) => re.is_match(s),
        (Alt::Integer(lo, hi), Value::Num(n)) => (*lo..=*hi).contains(n),
        (Alt::Duration { lo, hi, step }, Value::Duration(d)) => {
            (*lo..=*hi).contains(d) && d % step == 0
        }
        (Alt::Literal(l), v) => l == v,
        (Alt::Ref(i), v) => member(&defs[*i].alts, v, defs),
        (Alt::Object { fields, .. }, Value::Object(o)) => {
            o.keys().all(|k| fields.iter().any(|(f, _)| f == k))
                && fields.iter().all(|(f, alts)| match o.get(f) {
                    Some(x) => member(alts, x, defs),
                    None => alts.iter().any(|a| matches!(a, Alt::Absent)),
                })
        }
        (
            Alt::List {
                element,
                unique,
                lo,
                hi,
            },
            Value::List(items),
        ) => {
            (*lo..=*hi).contains(&items.len())
                && items.iter().all(|x| member_alt(element, x, defs))
                && (0..items.len()).all(|i| !repeats(unique.as_ref(), &items[..i], &items[i]))
        }
        _ => false,
    }
}

/// The alternative of `alts` that `v` is a value of, looking through `Ref`, if any.
fn producer<'a>(alts: &'a [Alt], v: &Value, defs: &'a [RandomDef]) -> Option<&'a Alt> {
    alts.iter().find_map(|a| match a {
        Alt::Ref(i) => producer(&defs[*i].alts, v, defs),
        a if member_alt(a, v, defs) => Some(a),
        _ => None,
    })
}

/// One step into a value: an object's field or a list's element.
#[derive(Debug, Clone)]
enum Step {
    Field(String),
    Element(usize),
}

/// A place in a valid value where `invalid` can change something: a value, with the alternatives of its
/// position, or an optional field that was left out.
enum Site<'a> {
    Value {
        path: Vec<Step>,
        alts: &'a [Alt],
        value: &'a Value,
    },
    Missing {
        path: Vec<Step>,
        field: String,
    },
}

/// Chooses where `invalid` changes `v`: here, or somewhere inside one of its fields or elements. Each choice
/// is 0 for "here", or picks a field, in the order the generator lists its fields, or an element, so that a
/// choice keeps its meaning while the shrinker simplifies other parts of the value.
fn site<'a>(
    v: &'a Value,
    alts: &'a [Alt],
    defs: &'a [RandomDef],
    mut path: Vec<Step>,
    c: &mut Choices,
) -> Site<'a> {
    let here = |path| Site::Value {
        path,
        alts,
        value: v,
    };
    match (producer(alts, v, defs), v) {
        (Some(Alt::Object { fields, .. }), Value::Object(o)) if !fields.is_empty() => {
            let i = c.draw(fields.len() as u64) as usize;
            if i == 0 {
                return here(path);
            }
            let (name, field_alts) = &fields[i - 1];
            match o.get(name) {
                Some(x) => {
                    path.push(Step::Field(name.clone()));
                    site(x, field_alts, defs, path, c)
                }
                None => Site::Missing {
                    path,
                    field: name.clone(),
                },
            }
        }
        (Some(Alt::List { element, .. }), Value::List(items)) if !items.is_empty() => {
            let i = c.draw(items.len() as u64) as usize;
            if i == 0 {
                return here(path);
            }
            path.push(Step::Element(i - 1));
            site(&items[i - 1], std::slice::from_ref(element), defs, path, c)
        }
        _ => here(path),
    }
}

/// Values of each JSON type, simplest first, for "a value of another type".
fn other_types(v: Option<&Value>) -> Vec<Value> {
    [
        Value::Null,
        Value::Bool(true),
        Value::Num(0),
        Value::Fraction(0),
        Value::Text(String::new()),
        Value::List(Vec::new()),
        Value::Object(BTreeMap::new()),
    ]
    .into_iter()
    .filter(|o| v.is_none_or(|v| o.kind() != v.kind()))
    .collect()
}

/// Text of exactly `n` characters: `s` cut short, or filled up with `a`.
fn resized(s: &str, n: usize) -> String {
    s.chars().chain(std::iter::repeat('a')).take(n).collect()
}

/// The values a site can be changed to, as whole new values of `root`, simplest first (ADR 0028).
fn changes(root: &Value, site: &Site, defs: &[RandomDef]) -> Vec<Value> {
    let (path, alts, value) = match site {
        Site::Missing { path, field } => {
            return other_types(None)
                .into_iter()
                .map(|v| update(root, path, &|o| with_field(o, field, v.clone())))
                .collect();
        }
        Site::Value { path, alts, value } => (path, *alts, *value),
    };
    let mut out: Vec<Value> = other_types(Some(value));
    match (producer(alts, value, defs), value) {
        (Some(Alt::Integer(lo, hi)), Value::Num(n)) => {
            out.extend(lo.checked_sub(1).map(Value::Num));
            out.extend(hi.checked_add(1).map(Value::Num));
            out.push(Value::Fraction(*n));
        }
        (Some(Alt::TextLength(lo, hi)), Value::Text(s)) => {
            if *lo > 0 {
                out.push(Value::Text(resized(s, lo - 1)));
            }
            out.push(Value::Text(resized(s, hi + 1)));
        }
        (Some(Alt::Matching(_, re)), Value::Text(s)) => {
            let mut shorter = s.clone();
            shorter.pop();
            out.extend(
                [
                    format!("{s}!"),
                    shorter,
                    s.to_lowercase(),
                    s.to_uppercase(),
                    String::new(),
                ]
                .into_iter()
                .filter(|t| !re.is_match(t))
                .take(2)
                .map(Value::Text),
            );
        }
        (Some(Alt::Literal(Value::Text(t))), _) => {
            let changed = if t.to_uppercase() != *t {
                t.to_uppercase()
            } else if t.to_lowercase() != *t {
                t.to_lowercase()
            } else {
                format!("{t}x")
            };
            out.push(Value::Text(changed));
        }
        (Some(Alt::Object { fields, .. }), Value::Object(o)) => {
            let mut objects = Vec::new();
            for (name, field_alts) in fields {
                if o.contains_key(name) && !field_alts.iter().any(|a| matches!(a, Alt::Absent)) {
                    let mut without = o.clone();
                    without.remove(name);
                    objects.push(without);
                }
            }
            let extra = ["", "x", "extra"]
                .into_iter()
                .find(|k| !fields.iter().any(|(f, _)| f == k))
                .expect("one of three names is free");
            let mut with = o.clone();
            with.insert(extra.to_string(), Value::Num(0));
            objects.push(with);
            out.extend(objects.into_iter().map(Value::Object));
        }
        (Some(Alt::List { unique, lo, hi, .. }), Value::List(items)) => {
            if *lo > 0 && items.len() >= *lo {
                out.push(Value::List(items[..lo - 1].to_vec()));
            }
            if !items.is_empty() {
                let longer: Vec<Value> = items.iter().cycle().take(hi + 1).cloned().collect();
                out.push(Value::List(longer));
            }
            if let (Some(u), Some(first)) = (unique, items.first()) {
                let copy = match (u, items.get(1)) {
                    (Unique::By(f), Some(Value::Object(second))) => match first {
                        Value::Object(o) if o.contains_key(f) => {
                            let mut second = second.clone();
                            second.insert(f.clone(), o[f].clone());
                            Some(Value::Object(second))
                        }
                        _ => None,
                    },
                    _ => Some(first.clone()),
                };
                if let Some(copy) = copy {
                    let mut repeated = items.clone();
                    if repeated.len() >= 2 {
                        repeated[1] = copy;
                    } else {
                        repeated.push(copy);
                    }
                    out.push(Value::List(repeated));
                }
            }
        }
        _ => {}
    }
    out.into_iter()
        .map(|v| update(root, path, &|_| v.clone()))
        .collect()
}

fn with_field(o: &Value, field: &str, v: Value) -> Value {
    let mut o = match o {
        Value::Object(o) => o.clone(),
        _ => unreachable!("a missing field is in an object"),
    };
    o.insert(field.to_string(), v);
    Value::Object(o)
}

/// `root` with the value at `path` replaced by `f` of it.
fn update(root: &Value, path: &[Step], f: &dyn Fn(&Value) -> Value) -> Value {
    match path.split_first() {
        None => f(root),
        Some((Step::Field(name), rest)) => {
            let Value::Object(o) = root else {
                unreachable!("a path follows the value")
            };
            let mut o = o.clone();
            let inner = update(&o[name], rest, f);
            o.insert(name.clone(), inner);
            Value::Object(o)
        }
        Some((Step::Element(i), rest)) => {
            let Value::List(items) = root else {
                unreachable!("a path follows the value")
            };
            let mut items = items.clone();
            items[*i] = update(&items[*i], rest, f);
            Value::List(items)
        }
    }
}

/// A value one change away from a value of `alts`, and not itself a value of it (ADR 0028). The valid value,
/// the place of the change and the change are choices, so the shrinker moves towards the simplest change in
/// the simplest valid value.
pub fn invalid(alts: &[Alt], sources: &Sources, c: &mut Choices) -> Value {
    let defs = sources.defs;
    let valid = c.span(|c| draw(alts, sources, c));
    for _ in 0..INVALID_ATTEMPTS {
        let candidate = c.span(|c| {
            let place = site(&valid, alts, defs, Vec::new(), c);
            let options = changes(&valid, &place, defs);
            pick(c, &options).clone()
        });
        if !member(alts, &candidate, defs) {
            return candidate;
        }
    }
    other_types(None)
        .into_iter()
        .find(|v| !member(alts, v, defs))
        .expect("a definition does not draw every type")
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

    fn no_state() -> BTreeMap<String, Vec<Value>> {
        BTreeMap::new()
    }

    #[test]
    fn earlier_is_skipped_until_something_was_drawn() {
        let alts = [Alt::Earlier(0), Alt::Text];
        let state = no_state();
        let none = [vec![]];
        let sources = Sources {
            earlier: &none,
            members: &state,
            defs: &[],
        };
        // The choice of alternative is drawn, and the ready one is used.
        let mut c = Choices::replay(&[0]);
        assert_eq!(draw(&alts, &sources, &mut c), Value::Text(String::new()));
        assert_eq!(c.drawn(), &[0, 0]);

        let earlier = [vec![Value::Text("k".into())]];
        let sources = Sources {
            earlier: &earlier,
            members: &state,
            defs: &[],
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
            members: &state,
            defs: &[],
        };
        let draw = |choices: &[u64]| draw(&alts, &sources, &mut Choices::replay(choices));
        assert_eq!(draw(&[0, 0]), Value::Duration(1_000));
        assert_eq!(draw(&[0, 4]), Value::Duration(5_000));
        assert_eq!(draw(&[3, 1]), Value::Duration(86_400_000));
    }

    #[test]
    fn one_of_draws_in_the_order_values_entered_the_state() {
        let state = BTreeMap::from([("s".to_string(), vec![Value::Num(3), Value::Num(1)])]);
        let sources = Sources {
            earlier: &[],
            members: &state,
            defs: &[],
        };
        let alts = [Alt::OneOf("s".into())];
        assert_eq!(
            draw(&alts, &sources, &mut Choices::replay(&[0])),
            Value::Num(3)
        );
        assert_eq!(
            draw(&alts, &sources, &mut Choices::replay(&[1])),
            Value::Num(1)
        );

        let state = BTreeMap::from([("s".to_string(), vec![])]);
        let sources = Sources {
            earlier: &[],
            members: &state,
            defs: &[],
        };
        assert!(!ready(&alts, &sources));
    }

    /// The `random` definitions of a specification, by name.
    fn defs(src: &str) -> Vec<RandomDef> {
        let file = crate::parser::parse(src).unwrap();
        crate::check::check(&file, std::path::Path::new("."))
            .unwrap()
            .randoms
    }

    const ORDERS: &str = include_str!("../../../corpus/orders/orders.pbt");

    proptest::proptest! {
        #[test]
        fn drawn_values_are_members_and_invalid_values_are_not(
            choices in proptest::collection::vec(proptest::num::u64::ANY, 0..400)
        ) {
            let defs = defs(ORDERS);
            let orders = defs.iter().position(|d| d.name == "orders").unwrap();
            let state = no_state();
            let sources = Sources { earlier: &[], members: &state, defs: &defs };
            let valid = draw(&defs[orders].alts, &sources, &mut Choices::replay(&choices));
            proptest::prop_assert!(member(&defs[orders].alts, &valid, &defs), "{} is not an order", valid);
            let bad = invalid(&defs[orders].alts, &sources, &mut Choices::replay(&choices));
            proptest::prop_assert!(!member(&defs[orders].alts, &bad, &defs), "{} is an order", bad);
        }
    }

    #[test]
    fn the_simplest_value_takes_the_first_alternatives() {
        let defs = defs(ORDERS);
        let orders = defs.iter().position(|d| d.name == "orders").unwrap();
        let state = no_state();
        let sources = Sources {
            earlier: &[],
            members: &state,
            defs: &defs,
        };
        let simplest = draw(&defs[orders].alts, &sources, &mut Choices::replay(&[]));
        assert_eq!(
            simplest.to_json().to_string(),
            r#"{"customer":{"email":"0@0","name":"0"},"items":[{"quantity":1,"sku":"AAA-000","unit_price":0}],"shipping":"pickup"}"#
        );
        // The simplest invalid value is the simplest valid one, changed at the top: `null`.
        let bad = invalid(&defs[orders].alts, &sources, &mut Choices::replay(&[]));
        assert_eq!(bad, Value::Null);
    }

    #[test]
    fn invalid_changes_one_place() {
        let defs = defs(
            "service s { image = \"i\" platform server { port api = 1 } }\nrandom items = {\"sku\": text matching /[A-Z]{3}/, \"n\": integer between 1 and 9}\nrandom xs = list of items unique by \"sku\" with length between 1 and 3\naction a(x from xs) { do http POST \"/\" to s.api with body x\n expect response with status 200 }\n",
        );
        let state = no_state();
        let sources = Sources {
            earlier: &[],
            members: &state,
            defs: &defs,
        };
        // The simplest valid list takes 7 choices: one item, `AAA` and 1, and no more. Then the change: into
        // the list's first element (1), its field `n` (2), and the seventh change there, one below the lower
        // bound (6).
        let choices = [0, 0, 0, 0, 0, 0, 0, 1, 2, 6];
        let bad = invalid(&defs[1].alts, &sources, &mut Choices::replay(&choices));
        assert_eq!(bad.to_json().to_string(), r#"[{"n":0,"sku":"AAA"}]"#);
    }
}
