//! The interface every worker CLI implements.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use pitcrew_core::{ErrorCode, Event, Permission, Usage};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// Whether a CLI is signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedIn {
    /// Its status command says so.
    Yes,
    /// Its status command says it isn't.
    No,
    /// It has no status command.
    Unknown,
}

/// What can be learned about a CLI without running a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// Whether the program was found.
    pub installed: bool,
    /// Its version, if it said.
    pub version: Option<String>,
    /// Sign-in state.
    pub signed_in: SignedIn,
}

/// One task for a worker.
#[derive(Debug, Clone)]
pub struct RunRequest {
    /// What to do.
    pub prompt: String,
    /// The folder to work in.
    pub cwd: PathBuf,
    /// Model; the CLI's default when absent.
    pub model: Option<String>,
    /// How much the worker may do.
    pub permission: Permission,
    /// Session to continue.
    pub resume: Option<String>,
    /// Longest the run may take.
    pub timeout: Duration,
    /// Commands the worker may run to check its own work, spelled out in full.
    /// They come from the card and from `[verify]`, so they are ones pitcrew
    /// already trusts. A CLI that asks before running commands is told these.
    pub commands: Vec<String>,
}

/// A run that couldn't start.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct RunError {
    /// Kind of failure.
    pub code: ErrorCode,
    /// What happened and what to do about it.
    pub message: String,
}

/// How a run ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    /// The model's final answer.
    pub final_text: Option<String>,
    /// The CLI's session id.
    pub session_id: Option<String>,
    /// Resources used.
    pub usage: Usage,
    /// Present when the run failed.
    pub error: Option<(ErrorCode, String)>,
    /// When a usage limit resets, if the run hit one and the CLI said.
    pub resets_at_ms: Option<u64>,
    /// The last usage meter reading the CLI sent.
    pub meter: Option<f64>,
}

impl Outcome {
    /// Folds one event into the outcome.
    pub fn record(&mut self, event: &Event) {
        match event {
            Event::Started { session_id, .. } => self.session_id.clone_from(session_id),
            Event::Usage(usage) => self.usage = usage.clone(),
            Event::Completed { text } => self.final_text = Some(text.clone()),
            Event::Failed { code, message } => self.error = Some((*code, message.clone())),
            Event::RateLimited { resets_at_ms, .. } => self.resets_at_ms = *resets_at_ms,
            Event::Meter { used } => self.meter = Some(*used),
            _ => {}
        }
    }
}

/// Asks a run to stop. Can be cloned and used from anywhere.
#[derive(Debug, Clone)]
pub struct Canceller(pub(crate) watch::Sender<bool>);

impl Canceller {
    /// Stops the run and everything it started.
    pub fn cancel(&self) {
        // Fails only if the run already ended.
        let _ = self.0.send(true);
    }
}

/// A running task.
#[derive(Debug)]
pub struct RunHandle {
    pub(crate) canceller: Canceller,
    pub(crate) task: JoinHandle<Outcome>,
}

impl RunHandle {
    /// A handle that can stop this run.
    #[must_use]
    pub fn canceller(&self) -> Canceller {
        self.canceller.clone()
    }

    /// Waits for the run to end.
    pub async fn wait(self) -> Outcome {
        match self.task.await {
            Ok(outcome) => outcome,
            Err(e) => Outcome {
                error: Some((ErrorCode::CliError, format!("the runner crashed: {e}"))),
                ..Outcome::default()
            },
        }
    }
}

/// A worker CLI.
#[async_trait]
pub trait Runner: Send + Sync {
    /// The name used in configuration, such as `codex`.
    fn name(&self) -> &str;

    /// Whether a resumed run reports the tokens of its whole session, earlier
    /// runs included, instead of only its own.
    fn counts_whole_session(&self) -> bool {
        false
    }

    /// Looks for the program and its status, without reading credential files.
    async fn probe(&self) -> Probe;

    /// How much of the usage meter is spent, if the CLI can say without running
    /// a task. Only the difference between two readings means anything.
    async fn meter(&self) -> Option<f64> {
        None
    }

    /// Starts a task and returns at once. Events arrive on `events`; the last
    /// one is `completed` or `failed`.
    async fn start(
        &self,
        request: RunRequest,
        events: mpsc::Sender<Event>,
    ) -> Result<RunHandle, RunError>;
}
