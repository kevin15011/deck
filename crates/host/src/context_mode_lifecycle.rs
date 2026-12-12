use super::{Outcome, Status};
use std::path::{Path, PathBuf};

#[path = "context_mode_generation.rs"]
mod generation;

pub(crate) use generation::codex_runtime;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Operation {
    Install,
    Update,
    Migrate,
    Refresh,
    Repair,
    Enable,
    Disable,
    Uninstall,
}

pub(super) struct Report {
    pub status: Status,
    pub outcome: Option<Outcome>,
    pub source: String,
    pub plugin: String,
    pub mcp: String,
    pub hooks: String,
    pub effective: String,
    pub loaded_version: Option<String>,
    pub available_version: Option<String>,
    pub verified: bool,
    pub actions: Vec<Operation>,
    pub diagnostic: Option<String>,
}

impl Report {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            outcome: None,
            source: "unknown".into(),
            plugin: "unknown".into(),
            mcp: "unverified".into(),
            hooks: "unverified".into(),
            effective: "unverified".into(),
            loaded_version: None,
            available_version: None,
            verified: false,
            actions: vec![Operation::Refresh],
            diagnostic: None,
        }
    }
}

pub(super) struct Probe {
    pub version: Option<String>,
    pub tools: Vec<String>,
}
