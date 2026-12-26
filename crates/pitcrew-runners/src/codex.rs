//! Codex (`codex`) as a worker.
//!
//! Runs `codex exec --json` and turns its lines into pitcrew's events. The line
//! format follows `exec_events.rs` of Codex 0.178.0; it has **not** yet been
//! checked against a recorded signed-in run. Lines this code doesn't know are
//! kept as `Raw` events, and a run that ends without a result is a failure.
//! pitcrew never reads Codex's sign-in files; run `codex login` yourself.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event, Permission, Usage};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::agy::classify;
use crate::probe::{find_program, probe_cli_as};
use crate::process::Spec;
use crate::runner::{Probe, RunError, RunHandle, RunRequest, Runner, SignedIn};
use crate::stream::{Lines, drive, inside};

/// Codex as a worker.
#[derive(Debug, Clone)]
pub struct CodexRunner {
    name: String,
    path: Option<PathBuf>,
    env: Vec<(String, String)>,
}

impl CodexRunner {
    /// `path` is the full path to `codex`, for when it isn't on PATH.
    #[must_use]
    pub fn new(name: impl Into<String>, path: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            path,
            env: Vec::new(),
        }
    }

    /// Settings given to the program, such as `CODEX_HOME` for another account.
    #[must_use]
    pub fn with_env(mut self, env: impl IntoIterator<Item = (String, String)>) -> Self {
        self.env = env.into_iter().collect();
        self
    }

    fn program(&self, cwd: &Path) -> Option<PathBuf> {
        match &self.path {
            Some(path) => path.is_file().then(|| path.clone()),
            None => find_program("codex", cwd),
        }
    }
}

/// The command-line arguments for one run. The prompt goes on standard input.
#[must_use]
pub fn arguments(request: &RunRequest) -> Vec<OsString> {
    let sandbox = match request.permission {
        Permission::ReadOnly => "read-only",
        Permission::Edit => "workspace-write",
        Permission::Full => "danger-full-access",
    };
    let mut args: Vec<OsString> = vec!["exec".into()];
    if request.resume.is_some() {
        args.push("resume".into());
    }
    args.push("--json".into());
    args.push("--skip-git-repo-check".into());
    // `exec resume` has no `--sandbox`, so both forms use the setting.
    args.extend(["-c".into(), format!("sandbox_mode=\"{sandbox}\"").into()]);
    if cfg!(windows) && request.permission == Permission::Edit {
        // Without this Codex falls back to read-only on Windows and can't edit.
        args.extend(["-c".into(), "windows.sandbox=\"unelevated\"".into()]);
    }
    if let Some(model) = &request.model {
        args.extend(["--model".into(), model.into()]);
    }
    if let Some(id) = &request.resume {
        args.push(id.into());
    }
    // `-` reads the prompt from standard input.
    args.push("-".into());
    args
}

/// What the stream says, as events.
#[derive(Debug, Default)]
pub struct CodexStream {
    cwd: PathBuf,
    answer: String,
    done: bool,
}

impl CodexStream {
    /// For a run in `cwd`; file paths are made relative to it.
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            ..Self::default()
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
            Some("thread.started") => vec![Event::Started {
                session_id: value["thread_id"].as_str().map(String::from),
                model: None,
            }],
            Some("turn.started" | "item.updated") => Vec::new(),
            Some("item.started") => Self::started(&value["item"]),
            Some("item.completed") => self.completed(&value["item"]).unwrap_or_else(raw),
            Some("turn.completed") => {
                self.done = true;
                vec![
                    Event::Usage(usage(&value["usage"])),
                    Event::Completed {
                        text: self.answer.trim_end().to_string(),
                    },
                ]
            }
            Some("turn.failed") => {
                self.done = true;
                let why = value["error"]["message"].as_str().unwrap_or("turn failed");
                failure(why)
            }
            // Codex also reports errors it then recovers from, so this isn't the end.
            _ => raw(),
        }
    }

    fn started(item: &Value) -> Vec<Event> {
        let call = |tool: &str, input: Value| {
            vec![Event::ToolCall {
                tool: tool.to_string(),
                input,
            }]
        };
        match item["type"].as_str() {
            Some("command_execution") => call("command", json!({"command": item["command"]})),
            Some("mcp_tool_call") => call(
                item["tool"].as_str().unwrap_or("mcp"),
                item["arguments"].clone(),
            ),
            Some("web_search") => call("web_search", json!({"query": item["query"]})),
            _ => Vec::new(),
        }
    }

    fn completed(&mut self, item: &Value) -> Option<Vec<Event>> {
        match item["type"].as_str()? {
            "agent_message" => {
                let text = item["text"].as_str()?.to_string();
                self.answer.clone_from(&text);
                Some(vec![Event::Message { text }])
            }
            "file_change" => {
                if item["status"].as_str() == Some("failed") {
                    return Some(Vec::new());
                }
                let mut events = vec![Event::ToolCall {
                    tool: "file_change".into(),
                    input: json!({"changes": item["changes"]}),
                }];
                events.extend(
                    item["changes"]
                        .as_array()?
                        .iter()
                        .filter_map(|c| inside(&self.cwd, c["path"].as_str()?))
                        .map(|path| Event::FileChange { path }),
                );
                Some(events)
            }
            "command_execution" | "mcp_tool_call" | "web_search" | "reasoning" | "todo_list" => {
                Some(Vec::new())
            }
            _ => None,
        }
    }
}

impl Lines for CodexStream {
    fn line(&mut self, line: &str) -> Vec<Event> {
        CodexStream::line(self, line)
    }

    fn finished(&self) -> bool {
        self.done
    }
}

/// A failed turn, noting a usage limit when the message names one.
fn failure(why: &str) -> Vec<Event> {
    let code = classify(why);
    let mut events = Vec::new();
    if matches!(code, ErrorCode::RateLimited | ErrorCode::QuotaExhausted) {
        events.push(Event::RateLimited {
            resets_at_ms: None,
            message: why.lines().next().unwrap_or_default().to_string(),
        });
    }
    events.push(Event::Failed {
        code,
        message: why.trim().to_string(),
    });
    events
}

/// Codex counts cached tokens inside `input_tokens`; pitcrew keeps them apart.
fn usage(usage: &Value) -> Usage {
    let cached = usage["cached_input_tokens"].as_u64();
    Usage {
        input_tokens: usage["input_tokens"]
            .as_u64()
            .map(|n| n.saturating_sub(cached.unwrap_or(0))),
        output_tokens: usage["output_tokens"].as_u64(),
        cache_read_tokens: cached,
        cost_usd_estimate: None,
        duration_ms: None,
    }
}

#[async_trait]
impl Runner for CodexRunner {
    fn name(&self) -> &str {
        &self.name
    }

    fn counts_whole_session(&self) -> bool {
        true
    }

    async fn probe(&self) -> Probe {
        let here = std::env::current_dir().unwrap_or_default();
        match self.program(&here) {
            Some(program) => probe_cli_as("codex", Some(&program), &self.env).await,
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
                "codex was not found; install it or set runners.{}.path to its full path",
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
        let stream = CodexStream::new(request.cwd);
        Ok(drive("codex".into(), spec, stream, events))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Built from the published event types, not recorded from a signed-in run.
    const EDIT: &str = include_str!("../tests/fixtures/codex/edit_from_schema.jsonl");

    fn request(permission: Permission, resume: Option<&str>) -> RunRequest {
        RunRequest {
            prompt: "do it".into(),
            cwd: PathBuf::from("w"),
            model: Some("m".into()),
            permission,
            resume: resume.map(String::from),
            timeout: Duration::from_secs(1),
            commands: Vec::new(),
        }
    }

    fn text(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_new_run_and_a_resumed_one_keep_the_sandbox() {
        let new = text(&arguments(&request(Permission::Edit, None)));
        assert_eq!(new[..2], ["exec", "--json"]);
        assert!(new.contains(&"sandbox_mode=\"workspace-write\"".to_string()));
        assert_eq!(new.last().map(String::as_str), Some("-"));
        let again = text(&arguments(&request(Permission::ReadOnly, Some("t1"))));
        assert_eq!(again[..2], ["exec", "resume"]);
        assert!(again.contains(&"sandbox_mode=\"read-only\"".to_string()));
        assert_eq!(again[again.len() - 2..], ["t1", "-"]);
        let full = text(&arguments(&request(Permission::Full, None)));
        assert!(full.contains(&"sandbox_mode=\"danger-full-access\"".to_string()));
    }

    #[test]
    fn an_edit_becomes_events_with_cached_tokens_kept_apart() {
        let mut stream = CodexStream::new("C:\\work");
        let all: Vec<Event> = EDIT.lines().flat_map(|l| stream.line(l)).collect();
        assert!(matches!(&all[0], Event::Started { session_id: Some(id), .. } if id == "t-1"));
        assert!(all.contains(&Event::FileChange {
            path: "hello.txt".into()
        }));
        let usage = all.iter().find_map(|e| match e {
            Event::Usage(u) => Some(u.clone()),
            _ => None,
        });
        let usage = usage.unwrap();
        assert_eq!(usage.input_tokens, Some(200));
        assert_eq!(usage.cache_read_tokens, Some(1000));
        assert_eq!(
            all.last(),
            Some(&Event::Completed {
                text: "done".into()
            })
        );
        assert!(stream.finished());
    }

    #[test]
    fn a_limit_is_a_limit_and_a_passing_error_is_not_the_end() {
        let mut stream = CodexStream::new("w");
        assert!(matches!(
            &stream.line(r#"{"type":"error","message":"reconnecting"}"#)[..],
            [Event::Raw { .. }]
        ));
        assert!(!stream.finished());
        let all = stream.line(
            r#"{"type":"turn.failed","error":{"message":"You've hit your usage limit. 429"}}"#,
        );
        assert!(matches!(all[0], Event::RateLimited { .. }));
        assert!(matches!(
            all[1],
            Event::Failed {
                code: ErrorCode::RateLimited,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn a_missing_codex_is_reported_with_the_fix() {
        let runner = CodexRunner::new("codex", Some(PathBuf::from("no/such/codex")));
        let (tx, _rx) = mpsc::channel(4);
        let error = runner
            .start(request(Permission::Edit, None), tx)
            .await
            .map(|_| ())
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::CliMissing);
        assert!(error.message.contains("runners.codex.path"));
    }
}
