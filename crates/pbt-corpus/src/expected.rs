//! The `expected.json` file of a corpus entry (ADR 0006).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub service: String,
    pub start: Vec<String>,
    /// The OCI image the service runs in inside a VM, pinned by digest (ADR 0010). The entry's own files
    /// are added to it at `/sut`.
    #[serde(default)]
    pub image: Option<String>,
    pub variants: BTreeMap<String, Variant>,
}

#[derive(Debug, Deserialize)]
pub struct Variant {
    pub description: String,
    /// `None` for the correct version, otherwise one of ADR 0004's violation kinds.
    pub violation: Option<String>,
    #[serde(default)]
    pub minimal_case: Vec<Step>,
}

/// One abstract operation, in the service-specific form `expected.json` uses.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Step {
    pub op: String,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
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

    /// The start command for `variant`. Port 0 makes the SUT pick a free port and announce it.
    pub fn argv(&self, variant: &str) -> Vec<String> {
        self.start
            .iter()
            .map(|a| a.replace("{port}", "0").replace("{variant}", variant))
            .collect()
    }
}
