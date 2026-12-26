//! The run loop shared by CLIs that print one JSON object per line.

use std::path::Path;

use pitcrew_core::{ErrorCode, Event};
use tokio::sync::{mpsc, watch};

use crate::process::{self, End, Spec};
use crate::runner::{Canceller, Outcome, RunHandle};

/// Turns one CLI's output lines into events.
pub(crate) trait Lines: Send + 'static {
    /// Reads one output line.
    fn line(&mut self, line: &str) -> Vec<Event>;
    /// Whether the run's final event has been produced.
    fn finished(&self) -> bool;
}

/// Starts `spec` and passes its events on as they arrive. A program that ends
/// without a result is reported as a failure.
pub(crate) fn drive(
    name: String,
    spec: Spec,
    mut lines: impl Lines,
    events: mpsc::Sender<Event>,
) -> RunHandle {
    let (cancel, cancelled) = watch::channel(false);
    let task = tokio::spawn(async move {
        let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
        let forward = tokio::spawn(async move {
            let mut outcome = Outcome::default();
            while let Some(event) = rx.recv().await {
                outcome.record(&event);
                // Nobody listening is fine; the outcome still matters.
                let _ = events.send(event).await;
            }
            outcome
        });
        let finished = process::run(spec, cancelled, |line| {
            for event in lines.line(&line) {
                // The receiver lives until this sender is dropped.
                let _ = tx.send(event);
            }
        })
        .await;
        if !lines.finished() {
            let _ = tx.send(ending(&name, finished));
        }
        drop(tx);
        forward.await.unwrap_or_else(|e| Outcome {
            error: Some((ErrorCode::CliError, format!("the runner crashed: {e}"))),
            ..Outcome::default()
        })
    });
    RunHandle {
        canceller: Canceller(cancel),
        task,
    }
}

/// The failure to report when the program ended without a result.
fn ending(name: &str, finished: std::io::Result<process::Finished>) -> Event {
    let failed = |code, message: String| Event::Failed { code, message };
    match finished {
        Err(e) => failed(ErrorCode::CliError, format!("couldn't start {name}: {e}")),
        Ok(f) => match f.end {
            End::TimedOut => failed(ErrorCode::Timeout, "the time limit passed".into()),
            End::Cancelled => failed(ErrorCode::Cancelled, "cancelled".into()),
            End::Exited(code) => {
                let how = code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
                let detail = f.stderr.trim();
                failed(
                    crate::agy::classify(detail),
                    format!("{name} exited with {how} and no result: {detail}"),
                )
            }
        },
    }
}

/// `path` relative to `cwd`, or unchanged if it is already relative. `None` for
/// a file outside the folder.
pub(crate) fn inside(cwd: &Path, path: &str) -> Option<String> {
    if Path::new(path).is_absolute() || path.starts_with('/') {
        crate::agy::relative(cwd, path)
    } else {
        Some(path.replace('\\', "/"))
    }
}
