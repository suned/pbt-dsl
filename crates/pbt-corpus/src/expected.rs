//! The `expected.json` file of a corpus entry (ADR 0006).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub service: String,
    pub variants: BTreeMap<String, Variant>,
}

#[derive(Debug, Deserialize)]
pub struct Variant {
    pub description: String,
    /// `None` for the correct version, otherwise one of ADR 0004's violation kinds.
    pub violation: Option<String>,
    #[serde(default)]
    pub minimal_case: Vec<Step>,
    /// The step that fails, and what was expected and observed there, in the entry's own form.
    #[serde(default)]
    pub failure: Option<serde_json::Value>,
}

/// One abstract operation, in the service-specific form `expected.json` uses: the operation's name and its
/// arguments, such as `{ "op": "put", "key": "a", "value": "" }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Step {
    pub op: String,
    #[serde(flatten)]
    pub args: BTreeMap<String, serde_json::Value>,
}

/// The directory of the corpus entry `name`.
pub fn entry_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus")
        .join(name)
}

impl Manifest {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("expected.json");
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
    }
}
