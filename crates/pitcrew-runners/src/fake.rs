//! A runner that replays a script, so everything above runners can be tested
//! without any AI CLI.

use std::fs;
use std::path::{Component, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event};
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
}

impl FakeRunner {
    /// A worker that writes nothing and succeeds with `text`.
    #[must_use]
    pub fn succeeding(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            events: vec![(Duration::ZERO, Event::Completed { text: text.into() })],
            writes: Vec::new(),
        }
    }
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
        let script = self.events.clone();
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
        };
        let (tx, _rx) = mpsc::channel(8);
        let handle = fake.start(request(PathBuf::from(".")), tx).await.unwrap();
        handle.canceller().cancel();
        assert_eq!(handle.wait().await.error.unwrap().0, ErrorCode::Cancelled);
    }
}
