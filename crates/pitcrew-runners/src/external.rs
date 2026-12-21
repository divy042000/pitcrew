//! A worker that is any program speaking pitcrew's line protocol, so a CLI that
//! pitcrew doesn't know can still be used by wrapping it in a small script.
//!
//! pitcrew writes one JSON request line to the program's standard input and
//! reads one JSON [`Event`] per line from its standard output. The last event
//! must be `completed` or `failed`. See `docs/src/adding-a-cli.md`.

use std::path::PathBuf;

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event};
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::probe::find_program;
use crate::process::{self, End, Spec};
use crate::runner::{Canceller, Outcome, Probe, RunError, RunHandle, RunRequest, Runner, SignedIn};

/// The protocol version written into every request.
pub const PROTOCOL: u32 = 1;

/// A worker that speaks pitcrew's line protocol.
#[derive(Debug, Clone)]
pub struct ExternalRunner {
    name: String,
    argv: Vec<String>,
    env: Vec<(String, String)>,
}

impl ExternalRunner {
    /// `argv[0]` is looked up on PATH only, never in the worktree, like
    /// acceptance commands are.
    #[must_use]
    pub fn new(name: impl Into<String>, argv: Vec<String>) -> Self {
        Self {
            name: name.into(),
            argv,
            env: Vec::new(),
        }
    }

    /// Settings given to the program, such as which account's sign-in folder it
    /// uses. The configuration has already refused names that hold secrets.
    #[must_use]
    pub fn with_env(mut self, env: impl IntoIterator<Item = (String, String)>) -> Self {
        self.env = env.into_iter().collect();
        self
    }
}

/// The one-line JSON request the program reads from standard input.
#[must_use]
pub fn request_line(request: &RunRequest) -> String {
    json!({
        "protocol": PROTOCOL,
        "prompt": request.prompt,
        "cwd": request.cwd,
        "model": request.model,
        "permission": request.permission,
        "resume": request.resume,
        "timeout_s": request.timeout.as_secs(),
    })
    .to_string()
}

/// Reads one output line: an event if it is one, otherwise a raw line.
#[must_use]
pub fn parse_line(line: &str) -> Event {
    serde_json::from_str(line).unwrap_or_else(|_| Event::Raw {
        line: line.to_string(),
    })
}

#[async_trait]
impl Runner for ExternalRunner {
    fn name(&self) -> &str {
        &self.name
    }

    async fn probe(&self) -> Probe {
        let found = self.argv.first().and_then(|program| {
            let here = std::env::current_dir().ok()?;
            find_program(program, &here)
        });
        Probe {
            installed: found.is_some(),
            version: None,
            signed_in: SignedIn::Unknown,
        }
    }

    async fn start(
        &self,
        request: RunRequest,
        events: mpsc::Sender<Event>,
    ) -> Result<RunHandle, RunError> {
        let missing = |why: String| RunError {
            code: ErrorCode::CliMissing,
            message: why,
        };
        let program = self
            .argv
            .first()
            .ok_or_else(|| missing(format!("runners.{}.command is empty", self.name)))?;
        let found: PathBuf = find_program(program, &request.cwd).ok_or_else(|| {
            missing(format!(
                "`{program}` was not found on PATH; check runners.{}.command",
                self.name
            ))
        })?;
        let spec = Spec {
            program: found,
            args: self.argv.iter().skip(1).map(Into::into).collect(),
            cwd: request.cwd.clone(),
            stdin: Some(format!("{}\n", request_line(&request))),
            timeout: request.timeout,
            keep_env: Vec::new(),
            env: self.env.clone(),
        };
        let (cancel, cancelled) = watch::channel(false);
        let task = tokio::spawn(async move {
            let mut outcome = Outcome::default();
            let mut sent = Vec::new();
            let finished = process::run(spec, cancelled, |line| sent.push(parse_line(&line))).await;
            let mut done = false;
            for event in sent {
                outcome.record(&event);
                done |= event.is_terminal();
                // Nobody listening is fine; the outcome still matters.
                let _ = events.send(event).await;
            }
            if !done {
                let event = ending(finished);
                outcome.record(&event);
                let _ = events.send(event).await;
            }
            outcome
        });
        Ok(RunHandle {
            canceller: Canceller(cancel),
            task,
        })
    }
}

/// The failure to report when the program ended without a final event.
fn ending(finished: std::io::Result<process::Finished>) -> Event {
    let failed = |code, message: String| Event::Failed { code, message };
    match finished {
        Err(e) => failed(
            ErrorCode::CliError,
            format!("couldn't start the runner: {e}"),
        ),
        Ok(f) => match f.end {
            End::TimedOut => failed(ErrorCode::Timeout, "the time limit passed".into()),
            End::Cancelled => failed(ErrorCode::Cancelled, "cancelled".into()),
            End::Exited(Some(0)) => failed(
                ErrorCode::ParseError,
                "the runner ended without a completed or failed event".into(),
            ),
            End::Exited(code) => {
                let code = code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
                failed(
                    ErrorCode::CliError,
                    format!("the runner exited with {code}: {}", f.stderr),
                )
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn lines_become_events() {
        assert_eq!(
            parse_line(r#"{"type":"completed","data":{"text":"done"}}"#),
            Event::Completed {
                text: "done".into()
            }
        );
        assert_eq!(
            parse_line("not json"),
            Event::Raw {
                line: "not json".into()
            }
        );
    }

    #[test]
    fn the_request_carries_the_protocol_version() {
        let request = RunRequest {
            prompt: "p".into(),
            cwd: PathBuf::from("w"),
            model: Some("m".into()),
            permission: pitcrew_core::Permission::ReadOnly,
            resume: None,
            timeout: Duration::from_secs(9),
            commands: Vec::new(),
        };
        let value: serde_json::Value = serde_json::from_str(&request_line(&request)).unwrap();
        assert_eq!(value["protocol"], 1);
        assert_eq!(value["permission"], "read_only");
        assert_eq!(value["model"], "m");
        assert_eq!(value["timeout_s"], 9);
    }
}
