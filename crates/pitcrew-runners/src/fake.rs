//! A runner that replays a script, so everything above runners can be tested
//! without any AI CLI.

use std::fs;
use std::path::{Component, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event, Usage};
use tokio::sync::{mpsc, watch};

use crate::runner::{Canceller, Outcome, Probe, RunError, RunHandle, RunRequest, Runner, SignedIn};

/// A scripted worker.
#[derive(Debug, Clone, Default)]
pub struct FakeRunner {
    /// The name it answers to.
    pub name: String,
    /// Events to send, each after a delay.
    pub events: Vec<(Duration, Event)>,
    /// Files to create in the working folder, to stand in for a code change.
    pub writes: Vec<(PathBuf, String)>,
    /// Makes the first run hit a usage limit that resets after this long.
    pub limit_first: Option<Duration>,
    /// Every request received, shared between clones.
    pub requests: Arc<Mutex<Vec<RunRequest>>>,
}

impl FakeRunner {
    /// A worker that writes nothing and succeeds with `text`.
    #[must_use]
    pub fn succeeding(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            events: vec![(Duration::ZERO, Event::Completed { text: text.into() })],
            writes: Vec::new(),
            ..Self::default()
        }
    }
}

/// What a run that hits a usage limit reports.
fn limited(resets_in: Duration) -> Vec<(Duration, Event)> {
    let resets_at = SystemTime::now() + resets_in;
    let resets_at_ms = resets_at
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok());
    let message = "usage limit reached".to_string();
    [
        Event::Started {
            session_id: Some("fake-session".into()),
            model: None,
        },
        Event::Usage(Usage {
            input_tokens: Some(1000),
            ..Usage::default()
        }),
        Event::RateLimited {
            resets_at_ms,
            message: message.clone(),
        },
        Event::Failed {
            code: ErrorCode::RateLimited,
            message,
        },
    ]
    .map(|e| (Duration::ZERO, e))
    .into()
}

#[async_trait]
impl Runner for FakeRunner {
    fn name(&self) -> &str {
        &self.name
    }

    async fn probe(&self) -> Probe {
        Probe {
            installed: true,
            version: Some("fake".into()),
            signed_in: SignedIn::Yes,
        }
    }

    async fn start(
        &self,
        request: RunRequest,
        events: mpsc::Sender<Event>,
    ) -> Result<RunHandle, RunError> {
        for (path, text) in &self.writes {
            if !path.components().all(|c| matches!(c, Component::Normal(_))) {
                return Err(RunError {
                    code: ErrorCode::CliError,
                    message: format!("fake write outside the folder: {}", path.display()),
                });
            }
            let target = request.cwd.join(path);
            target
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::write(&target, text))
                .map_err(|e| RunError {
                    code: ErrorCode::CliError,
                    message: e.to_string(),
                })?;
        }
        let first = {
            let mut seen = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
            seen.push(request.clone());
            seen.len() == 1
        };
        let script = match self.limit_first {
            Some(wait) if first => limited(wait),
            _ => self.events.clone(),
        };
        let (cancel, mut cancelled) = watch::channel(false);
        let task = tokio::spawn(async move {
            let mut outcome = Outcome::default();
            let deadline = tokio::time::Instant::now() + request.timeout;
            for (delay, event) in script {
                let event = tokio::select! {
                    () = tokio::time::sleep(delay) => event,
                    () = tokio::time::sleep_until(deadline) => Event::Failed {
                        code: ErrorCode::Timeout,
                        message: "the time limit passed".into(),
                    },
                    Ok(_) = cancelled.wait_for(|c| *c) => Event::Failed {
                        code: ErrorCode::Cancelled,
                        message: "cancelled".into(),
                    },
                };
                outcome.record(&event);
                let last = event.is_terminal();
                // Nobody listening is fine; the outcome still matters.
                let _ = events.send(event).await;
                if last {
                    break;
                }
            }
            outcome
        });
        Ok(RunHandle {
            canceller: Canceller(cancel),
            task,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pitcrew_core::Permission;

    fn request(cwd: PathBuf) -> RunRequest {
        RunRequest {
            prompt: "p".into(),
            cwd,
            model: None,
            permission: Permission::Edit,
            resume: None,
            timeout: Duration::from_secs(5),
            commands: Vec::new(),
        }
    }

    #[tokio::test]
    async fn replays_events_and_writes_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut fake = FakeRunner::succeeding("fake", "done");
        fake.writes = vec![("src/a.txt".into(), "x".into())];
        let (tx, mut rx) = mpsc::channel(8);
        let outcome = fake
            .start(request(dir.path().into()), tx)
            .await
            .unwrap()
            .wait()
            .await;
        assert_eq!(outcome.final_text.as_deref(), Some("done"));
        assert!(rx.recv().await.unwrap().is_terminal());
        assert!(dir.path().join("src/a.txt").exists());
    }

    #[tokio::test]
    async fn can_be_cancelled() {
        let fake = FakeRunner {
            name: "slow".into(),
            events: vec![(
                Duration::from_secs(60),
                Event::Completed {
                    text: "late".into(),
                },
            )],
            writes: vec![],
            ..FakeRunner::default()
        };
        let (tx, _rx) = mpsc::channel(8);
        let handle = fake.start(request(PathBuf::from(".")), tx).await.unwrap();
        handle.canceller().cancel();
        assert_eq!(handle.wait().await.error.unwrap().0, ErrorCode::Cancelled);
    }
}
