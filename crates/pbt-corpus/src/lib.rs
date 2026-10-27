//! Helpers for the reference corpus acceptance tests in `tests/` (ADR 0004, 0006): reading an entry's
//! `expected.json`, and comparing a shrunk case with its known minimal case. Each entry's specification is
//! a `.pbt` file next to it.

pub mod expected;
pub mod shape;
