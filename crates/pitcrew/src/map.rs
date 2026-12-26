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

/// Tools that read one file, as the CLIs name them.
const READING_TOOLS: [&str; 4] = ["Read", "read_file", "view_file", "view_file_outline"];
/// Tools that change a file.
const WRITING_TOOLS: [&str; 6] = [
    "Write",
    "Edit",
    "write_file",
    "write_to_file",
    "replace_file_content",
    "multi_replace_file_content",
];
/// Where a tool's input names the file.
const PATH_KEYS: [&str; 5] = ["file_path", "Path", "TargetFile", "AbsolutePath", "path"];

impl ExplorationMap {
    /// Files under `root` read by the tool call just before one that wrote.
    #[must_use]
    pub fn read_before_writing(&self, root: &Path) -> BTreeSet<String> {
        let before = self
            .tool_calls
            .windows(2)
            .filter(|pair| WRITING_TOOLS.contains(&pair[1].tool.as_str()))
            .map(|pair| pair[0].clone())
            .collect();
        Self {
            tool_calls: before,
            ..Self::default()
        }
        .files_read(root)
    }

    /// Files under `root` the worker read with a file tool. A CLI that reads
    /// with shell commands reports none.
    #[must_use]
    pub fn files_read(&self, root: &Path) -> BTreeSet<String> {
        let flat = |s: &str| s.replace('\\', "/");
        let root = flat(&root.to_string_lossy()).to_ascii_lowercase();
        let root = root.trim_end_matches('/');
        self.tool_calls
            .iter()
            .filter(|call| READING_TOOLS.contains(&call.tool.as_str()))
            .filter_map(|call| PATH_KEYS.iter().find_map(|key| call.input[*key].as_str()))
            .filter_map(|path| {
                let path = flat(path);
                if !Path::new(&path).is_absolute() && !path.starts_with('/') {
                    return Some(path);
                }
                let head = path.get(..root.len())?;
                let rest = path.get(root.len()..)?.strip_prefix('/')?;
                head.eq_ignore_ascii_case(root).then(|| rest.to_string())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_inside_the_folder_are_listed_relative_to_it() {
        let mut map = ExplorationMap::default();
        for (tool, input) in [
            ("Read", json!({"file_path": "C:\\work\\src\\a.rs"})),
            ("view_file", json!({"AbsolutePath": "C:/other/b.rs"})),
            ("Write", json!({"file_path": "C:\\work\\c.rs"})),
        ] {
            map.record(&Event::ToolCall {
                tool: tool.into(),
                input,
            });
        }
        let read: Vec<_> = map.files_read(Path::new("C:\\work")).into_iter().collect();
        assert_eq!(read, ["src/a.rs"]);
    }
}
