//! What a worker touched, taken from the events it reports. No model is asked.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use pitcrew_core::Event;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Tool calls kept for one job.
const MAX_CALLS: usize = 500;

/// One tool the worker used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUse {
    /// Tool name.
    pub tool: String,
    /// What it was given.
    pub input: Value,
}

/// The files and tools of one job, across every run of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorationMap {
    /// Files the worker reported changing.
    pub files_changed: BTreeSet<String>,
    /// Tools it used, oldest first.
    pub tool_calls: Vec<ToolUse>,
}

impl ExplorationMap {
    /// The map saved at `path`, or an empty one.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Takes what matters from one event.
    pub fn record(&mut self, event: &Event) {
        match event {
            Event::FileChange { path } => {
                self.files_changed.insert(path.clone());
            }
            Event::ToolCall { tool, input } if self.tool_calls.len() < MAX_CALLS => {
                self.tool_calls.push(ToolUse {
                    tool: tool.clone(),
                    input: input.clone(),
                });
            }
            _ => {}
        }
    }

    /// Saves the map, unless there is nothing in it.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if *self == Self::default() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_vec_pretty(self)?)
    }
}
