//! Jobs: one attempt to run one card on one worker.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ulid::Ulid;

use crate::card::Risk;
use crate::event::{ErrorCode, Usage};
use crate::review::Review;

/// Where a job is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting for a free worker.
    Queued,
    /// The worker is running.
    Running,
    /// The worker hit a usage limit and will continue after it resets.
    Paused,
    /// The worker finished and the acceptance commands passed.
    Succeeded,
    /// The worker or an acceptance command failed.
    Failed,
    /// Stopped on request.
    Cancelled,
    /// A reviewer accepted the change.
    Approved,
    /// A reviewer asked for changes.
    Rejected,
    /// The change is in the user's branch.
    Merged,
}

/// An attempted change of status that the job lifecycle doesn't allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a job can't go from {from:?} to {to:?}")]
pub struct TransitionError {
    /// Current status.
    pub from: JobStatus,
    /// Requested status.
    pub to: JobStatus,
}

impl JobStatus {
    /// Whether the lifecycle allows moving from `self` to `to`.
    #[must_use]
    pub fn can_become(self, to: Self) -> bool {
        use JobStatus::{
            Approved, Cancelled, Failed, Merged, Paused, Queued, Rejected, Running, Succeeded,
        };
        matches!(
            (self, to),
            (Queued | Paused, Running | Cancelled | Failed)
                // Back to queued when a warm session was lost, to start afresh.
                | (Running, Queued | Succeeded | Failed | Cancelled | Paused)
                | (Succeeded, Approved | Rejected)
                // Only the founder may merge a change a reviewer rejected.
                | (Rejected, Approved)
                | (Approved, Merged)
        )
    }

    /// The name used in JSON and the database.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Merged => "merged",
        }
    }
}

/// Why a job was started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// Write the change the card asks for.
    #[default]
    Build,
    /// Write the card's tests before the code.
    Tests,
    /// Review another job's change.
    Review,
}

/// One attempt to run one card on one worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Unique, time-ordered id.
    pub id: Ulid,
    /// The card being worked on.
    pub card_id: String,
    /// 1 for the first try.
    pub attempt: u32,
    /// Runner name.
    pub cli: String,
    /// Model, when one was chosen.
    pub model: Option<String>,
    /// Folder the worker runs in.
    pub worktree: Option<PathBuf>,
    /// Git branch holding the change.
    pub branch: Option<String>,
    /// The CLI's own session id.
    pub session_id: Option<String>,
    /// Current status.
    pub status: JobStatus,
    /// Creation time, in milliseconds since the Unix epoch.
    pub created_ms: u64,
    /// End time, in milliseconds since the Unix epoch.
    pub ended_ms: Option<u64>,
    /// Resources used.
    pub usage: Usage,
    /// Kind of failure, if it failed.
    pub error: Option<ErrorCode>,
    /// The worker's final message, or the failure detail.
    pub summary: Option<String>,
    /// When a paused job will continue, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub resume_at_ms: Option<u64>,
    /// Times a usage limit has paused it.
    #[serde(default)]
    pub pauses: u32,
    /// How risky the finished change is.
    #[serde(default)]
    pub risk: Option<Risk>,
    /// Why it was rated above low.
    #[serde(default)]
    pub risk_reasons: Vec<String>,
    /// Why the job was started.
    #[serde(default)]
    pub purpose: Purpose,
    /// The org-chart role it ran as, if it was given to a role.
    #[serde(default)]
    pub role: Option<String>,
    /// For a review job: the job whose change it reviews.
    #[serde(default)]
    pub reviews_job: Option<Ulid>,
    /// Answers from reviewers of this job's change.
    #[serde(default)]
    pub reviews: Vec<Review>,
    /// Why an earlier attempt at the card wasn't accepted, told to this one.
    #[serde(default)]
    pub feedback: Option<String>,
    /// Why the founder rejected this change, if they did.
    #[serde(default)]
    pub rejected_because: Option<String>,
    /// Set by a person who found, after the merge, that the change was wrong.
    #[serde(default)]
    pub flagged: Option<String>,
    /// The last time a running job was seen alive, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub heartbeat_ms: u64,
    /// The merge commit on the user's branch, once the change is merged.
    #[serde(default)]
    pub merged_commit: Option<String>,
    /// The commit that took a merged change back out, if someone did.
    #[serde(default)]
    pub undone: Option<String>,
    /// When the worker actually began running, milliseconds since the Unix epoch.
    #[serde(default)]
    pub started_ms: Option<u64>,
    /// Which parallel slot of its runner it ran in, counting from 1.
    #[serde(default)]
    pub slot: Option<u32>,
    /// The name of the hub client that asked for it.
    #[serde(default)]
    pub delegated_by: Option<String>,
    /// What the CLI last reported for the whole session, when it counts that way.
    #[serde(default)]
    pub session_usage: Usage,
    /// The usage meter before and after the run, as a share of the window.
    #[serde(default)]
    pub meter_before: Option<f64>,
    /// See `meter_before`.
    #[serde(default)]
    pub meter_after: Option<f64>,
    /// The experiment arm, when the card was part of one.
    #[serde(default)]
    pub arm: Option<String>,
    /// Files read outside the context bundle, per file in it.
    #[serde(default)]
    pub exploration: Option<f64>,
    /// Whether the worker continued an earlier card's session.
    #[serde(default)]
    pub warm: bool,
}

impl Job {
    /// A new queued job.
    #[must_use]
    pub fn new(card_id: impl Into<String>, cli: impl Into<String>, attempt: u32) -> Self {
        let id = Ulid::generate();
        Self {
            created_ms: id.timestamp_ms(),
            id,
            card_id: card_id.into(),
            attempt,
            cli: cli.into(),
            model: None,
            worktree: None,
            branch: None,
            session_id: None,
            status: JobStatus::Queued,
            ended_ms: None,
            usage: Usage::default(),
            error: None,
            summary: None,
            resume_at_ms: None,
            pauses: 0,
            risk: None,
            risk_reasons: Vec::new(),
            purpose: Purpose::default(),
            role: None,
            reviews_job: None,
            reviews: Vec::new(),
            feedback: None,
            rejected_because: None,
            flagged: None,
            heartbeat_ms: 0,
            merged_commit: None,
            undone: None,
            started_ms: None,
            slot: None,
            delegated_by: None,
            session_usage: Usage::default(),
            meter_before: None,
            meter_after: None,
            arm: None,
            exploration: None,
            warm: false,
        }
    }

    /// Changes the status, refusing moves the lifecycle doesn't allow.
    pub fn transition(&mut self, to: JobStatus) -> Result<(), TransitionError> {
        if !self.status.can_become(to) {
            return Err(TransitionError {
                from: self.status,
                to,
            });
        }
        self.status = to;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_follows_the_lifecycle() {
        let mut job = Job::new("C-1", "codex", 1);
        for to in [
            JobStatus::Running,
            JobStatus::Succeeded,
            JobStatus::Approved,
            JobStatus::Merged,
        ] {
            job.transition(to).unwrap();
        }
    }

    #[test]
    fn unreviewed_work_cannot_be_merged() {
        let mut job = Job::new("C-1", "codex", 1);
        job.transition(JobStatus::Running).unwrap();
        job.transition(JobStatus::Succeeded).unwrap();
        let err = job.transition(JobStatus::Merged).unwrap_err();
        assert_eq!(
            (err.from, err.to),
            (JobStatus::Succeeded, JobStatus::Merged)
        );
        assert_eq!(job.status, JobStatus::Succeeded);
    }

    #[test]
    fn a_rejected_change_can_still_be_approved_by_the_founder() {
        let mut job = Job::new("C-1", "codex", 1);
        for to in [
            JobStatus::Running,
            JobStatus::Succeeded,
            JobStatus::Rejected,
            JobStatus::Approved,
            JobStatus::Merged,
        ] {
            job.transition(to).unwrap();
        }
        assert!(!JobStatus::Rejected.can_become(JobStatus::Merged));
    }

    #[test]
    fn status_names_match_serde() {
        for s in [JobStatus::Queued, JobStatus::Merged, JobStatus::Cancelled] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
    }

    #[test]
    fn deserializes_without_terminal_board_fields() {
        let job = Job::new("C-1", "codex", 1);
        let mut value = serde_json::to_value(&job).unwrap();
        let obj = value.as_object_mut().unwrap();
        obj.remove("started_ms");
        obj.remove("slot");
        obj.remove("delegated_by");

        let deserialized: Job = serde_json::from_value(value).unwrap();
        assert_eq!(deserialized.started_ms, None);
        assert_eq!(deserialized.slot, None);
        assert_eq!(deserialized.delegated_by, None);
    }
}
