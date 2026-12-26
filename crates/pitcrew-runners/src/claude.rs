//! Claude Code (`claude`) as a worker. Off unless you turn it on.
//!
//! Runs the unmodified `claude -p` with `--output-format stream-json`, using
//! whatever account you signed it in with. The format was recorded from Claude
//! Code 2.1.358. pitcrew never reads its sign-in files.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event, Permission, Usage};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::agy::classify;
use crate::probe::{find_program, probe_cli_as};
use crate::process::Spec;
use crate::runner::{Probe, RunError, RunHandle, RunRequest, Runner, SignedIn};
use crate::stream::{Lines, drive, inside};

/// Tools that write a file.
const WRITING_TOOLS: [&str; 3] = ["Write", "Edit", "NotebookEdit"];

/// Claude Code as a worker.
#[derive(Debug, Clone)]
pub struct ClaudeRunner {
    name: String,
    path: Option<PathBuf>,
    env: Vec<(String, String)>,
}

impl ClaudeRunner {
    /// `path` is the full path to `claude`, for when it isn't on PATH.
    #[must_use]
    pub fn new(name: impl Into<String>, path: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path,
            env: Vec::new(),
        }
    }

    /// Settings given to the program, such as `CLAUDE_CONFIG_DIR`.
    #[must_use]
    pub fn with_env(mut self, env: impl IntoIterator<Item = (String, String)>) -> Self {
        self.env = env.into_iter().collect();
        self
    }

    fn program(&self, cwd: &Path) -> Option<PathBuf> {
        match &self.path {
            Some(path) => path.is_file().then(|| path.clone()),
            None => find_program("claude", cwd),
        }
    }
}

/// The command-line arguments for one run. The prompt goes on standard input.
#[must_use]
pub fn arguments(request: &RunRequest) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--strict-mcp-config",
        "--setting-sources",
    ]
    .map(Into::into)
    .to_vec();
    // Your personal hooks and rules don't apply to a worker. A reviewer loads none
    // at all: the project's could have been written by the change it is reading.
    args.push(match request.permission {
        Permission::ReadOnly => "".into(),
        _ => "project".into(),
    });
    let flags: &[&str] = match request.permission {
        Permission::ReadOnly => &["--permission-mode", "dontAsk", "--tools", "Read,Glob,Grep"],
        Permission::Edit => &["--permission-mode", "acceptEdits"],
        Permission::Full => &["--permission-mode", "bypassPermissions"],
    };
    args.extend(flags.iter().map(Into::into));
    if let Some(model) = &request.model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(id) = &request.resume {
        args.extend(["--resume".into(), id.into()]);
    }
    // Last, because this flag takes every argument after it.
    if !request.commands.is_empty() && request.permission == Permission::Edit {
        args.push("--allowedTools".into());
        args.extend(request.commands.iter().map(|c| format!("Bash({c})").into()));
    }
    args
}

/// What the stream says, as events.
#[derive(Debug, Default)]
pub struct ClaudeStream {
    cwd: PathBuf,
    done: bool,
}

impl ClaudeStream {
    /// For a run in `cwd`; file paths are made relative to it.
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            done: false,
        }
    }

    /// Reads one output line.
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        let raw = || {
            vec![Event::Raw {
                line: line.to_string(),
            }]
        };
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return raw();
        };
        match value["type"].as_str() {
            Some("system") if value["subtype"] == "init" => vec![Event::Started {
                session_id: value["session_id"].as_str().map(String::from),
                model: value["model"].as_str().map(String::from),
            }],
            // Other notices, and tool results, carry nothing pitcrew keeps.
            Some("system" | "user") => Vec::new(),
            Some("assistant") => self.assistant(&value["message"]),
            Some("rate_limit_event") => rate_limit(&value["rate_limit_info"]),
            Some("result") => self.result(&value),
            _ => raw(),
        }
    }

    fn assistant(&self, message: &Value) -> Vec<Event> {
        let mut events = Vec::new();
        // Text the CLI makes up itself (errors) is reported by the result line.
        if message["model"] == "<synthetic>" {
            return events;
        }
        for block in message["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") => {
                    if let Some(text) = block["text"].as_str().filter(|t| !t.trim().is_empty()) {
                        events.push(Event::Message { text: text.into() });
                    }
                }
                Some("tool_use") => {
                    let tool = block["name"].as_str().unwrap_or("tool").to_string();
                    let input = block["input"].clone();
                    let written = WRITING_TOOLS
                        .contains(&tool.as_str())
                        .then(|| {
                            input["file_path"]
                                .as_str()
                                .or_else(|| input["notebook_path"].as_str())
                        })
                        .flatten()
                        .and_then(|p| inside(&self.cwd, p));
                    events.push(Event::ToolCall { tool, input });
                    events.extend(written.map(|path| Event::FileChange { path }));
                }
                _ => {}
            }
        }
        events
    }

    fn result(&mut self, result: &Value) -> Vec<Event> {
        self.done = true;
        let mut events = vec![Event::Usage(usage(result))];
        let answer = result["result"].as_str().unwrap_or_default().trim_end();
        let failed = result["is_error"].as_bool().unwrap_or(false)
            || result["subtype"].as_str() != Some("success");
        if !failed {
            let text = match denied(&result["permission_denials"]) {
                Some(note) => format!("{answer}\n\n{note}"),
                None => answer.to_string(),
            };
            events.push(Event::Completed { text });
            return events;
        }
        let why = if answer.is_empty() {
            result["subtype"].as_str().unwrap_or("failed")
        } else {
            answer
        };
        let code = classify(why);
        if matches!(code, ErrorCode::RateLimited | ErrorCode::QuotaExhausted) {
            events.push(Event::RateLimited {
                resets_at_ms: None,
                message: why.lines().next().unwrap_or_default().to_string(),
            });
        }
        events.push(Event::Failed {
            code,
            message: why.to_string(),
        });
        events
    }
}

impl Lines for ClaudeStream {
    fn line(&mut self, line: &str) -> Vec<Event> {
        ClaudeStream::line(self, line)
    }

    fn finished(&self) -> bool {
        self.done
    }
}

/// The quota reading Claude sends during a run, and a limit if it was reached.
fn rate_limit(info: &Value) -> Vec<Event> {
    let mut events = Vec::new();
    let window = &info["unifiedWindows"]["five_hour"];
    if let Some(used) = window["utilization"].as_f64() {
        events.push(Event::Meter { used });
    }
    let status = info["status"].as_str().unwrap_or("allowed");
    if !status.starts_with("allowed") {
        events.push(Event::RateLimited {
            resets_at_ms: info["resetsAt"].as_u64().map(|s| s.saturating_mul(1000)),
            message: format!("usage limit reached ({status})"),
        });
    }
    events
}

/// What was refused, if anything was.
fn denied(denials: &Value) -> Option<String> {
    let names: Vec<&str> = denials
        .as_array()?
        .iter()
        .filter_map(|d| d["tool_name"].as_str())
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "claude was not allowed to use: {}. pitcrew allows edits and the card's own \
             check commands only.",
            names.join(", ")
        )
    })
}

/// New input includes what was written to the cache; cache reads are kept apart.
fn usage(result: &Value) -> Usage {
    let usage = &result["usage"];
    let fresh = usage["input_tokens"].as_u64();
    let written = usage["cache_creation_input_tokens"].as_u64();
    Usage {
        input_tokens: fresh.map(|n| n.saturating_add(written.unwrap_or(0))),
        output_tokens: usage["output_tokens"].as_u64(),
        cache_read_tokens: usage["cache_read_input_tokens"].as_u64(),
        cost_usd_estimate: result["total_cost_usd"].as_f64(),
        duration_ms: result["duration_ms"].as_u64(),
    }
}

#[async_trait]
impl Runner for ClaudeRunner {
    fn name(&self) -> &str {
        &self.name
    }

    async fn probe(&self) -> Probe {
        let here = std::env::current_dir().unwrap_or_default();
        match self.program(&here) {
            Some(program) => probe_cli_as("claude", Some(&program), &self.env).await,
            None => Probe {
                installed: false,
                version: None,
                signed_in: SignedIn::Unknown,
            },
        }
    }

    async fn start(
        &self,
        request: RunRequest,
        events: mpsc::Sender<Event>,
    ) -> Result<RunHandle, RunError> {
        let program = self.program(&request.cwd).ok_or_else(|| RunError {
            code: ErrorCode::CliMissing,
            message: format!(
                "claude was not found; install it or set runners.{}.path to its full path",
                self.name
            ),
        })?;
        let spec = Spec {
            program,
            args: arguments(&request),
            cwd: request.cwd.clone(),
            stdin: Some(request.prompt.clone()),
            timeout: request.timeout,
            keep_env: Vec::new(),
            env: self.env.clone(),
        };
        let stream = ClaudeStream::new(request.cwd);
        Ok(drive("claude".into(), spec, stream, events))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const EDIT: &str = include_str!("../tests/fixtures/claude/edit.jsonl");
    const BAD_MODEL: &str = include_str!("../tests/fixtures/claude/bad_model.jsonl");

    fn events(recording: &str) -> Vec<Event> {
        let mut stream = ClaudeStream::new("C:\\work");
        recording.lines().flat_map(|l| stream.line(l)).collect()
    }

    fn request(permission: Permission) -> RunRequest {
        RunRequest {
            prompt: "do it".into(),
            cwd: PathBuf::from("w"),
            model: Some("haiku".into()),
            permission,
            resume: Some("abc".into()),
            timeout: Duration::from_secs(1),
            commands: vec!["npm test".into()],
        }
    }

    #[test]
    fn a_recorded_edit_becomes_started_tools_files_meter_usage_and_an_answer() {
        let all = events(EDIT);
        assert!(matches!(
            &all[0],
            Event::Started { session_id: Some(_), model: Some(m) } if m == "claude-haiku-5-5"
        ));
        assert!(all.contains(&Event::FileChange {
            path: "hello.txt".into()
        }));
        assert!(all.contains(&Event::Meter { used: 0.01 }));
        let usage = all.iter().find_map(|e| match e {
            Event::Usage(u) => Some(u.clone()),
            _ => None,
        });
        let usage = usage.unwrap();
        assert_eq!(usage.input_tokens, Some(4 + 8237));
        assert_eq!(usage.cache_read_tokens, Some(38846));
        assert_eq!(usage.output_tokens, Some(123));
        assert_eq!(
            all.last(),
            Some(&Event::Completed {
                text: "done".into()
            })
        );
    }

    #[test]
    fn a_bad_model_is_a_clear_failure() {
        let all = events(BAD_MODEL);
        let Some(Event::Failed { code, message }) = all.last() else {
            panic!("{all:?}");
        };
        assert_eq!(*code, ErrorCode::CliError);
        assert!(message.contains("no-such-model"), "{message}");
        assert!(!all.iter().any(|e| matches!(e, Event::Message { .. })));
    }

    #[test]
    fn only_edits_and_the_cards_commands_are_allowed() {
        let args: Vec<String> = arguments(&request(Permission::Edit))
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"acceptEdits".to_string()));
        assert_eq!(args[args.len() - 2..], ["--allowedTools", "Bash(npm test)"]);
        let read = arguments(&request(Permission::ReadOnly));
        assert!(!read.iter().any(|a| a == "--allowedTools"));
        assert!(read.iter().any(|a| a == "Read,Glob,Grep"));
        assert!(!read.iter().any(|a| a == "project"));
        let full = arguments(&request(Permission::Full));
        assert!(full.iter().any(|a| a == "bypassPermissions"));
    }
}
