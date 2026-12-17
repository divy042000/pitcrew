//! What is waiting for a person, and what happened lately.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use pitcrew_core::{Job, JobStatus, Purpose};

/// Jobs whose change is waiting to be approved, oldest first.
#[must_use]
pub fn waiting(jobs: &[Job]) -> Vec<&Job> {
    jobs.iter()
        .filter(|j| j.purpose != Purpose::Review)
        .filter(|j| matches!(j.status, JobStatus::Succeeded | JobStatus::Approved))
        .collect()
}

/// A short report: what needs a decision, what is paused, and what ended or was
/// used since `since_ms`.
#[must_use]
pub fn digest(jobs: &[Job], since_ms: u64, now_ms: u64) -> String {
    let mut out = String::new();
    // Writing to a String can't fail.
    let pending = waiting(jobs);
    let _ = writeln!(out, "waiting for approval: {}", pending.len());
    for job in pending {
        let _ = writeln!(out, "  {}  {}  ({})", job.id, job.card_id, job.cli);
    }
    for job in jobs.iter().filter(|j| j.status == JobStatus::Paused) {
        let minutes = job
            .resume_at_ms
            .map_or(0, |at| at.saturating_sub(now_ms).div_ceil(60_000));
        let _ = writeln!(
            out,
            "paused: {} on {}, continues in about {minutes} min",
            job.card_id, job.cli
        );
    }
    let recent: Vec<&Job> = jobs
        .iter()
        .filter(|j| j.ended_ms.is_some_and(|t| t >= since_ms))
        .collect();
    let count = |status| recent.iter().filter(|j| j.status == status).count();
    let _ = writeln!(
        out,
        "merged: {}, failed: {}",
        count(JobStatus::Merged),
        count(JobStatus::Failed)
    );
    for job in recent.iter().filter(|j| j.status == JobStatus::Failed) {
        let why = job.summary.as_deref().unwrap_or("a check failed");
        let first = why.lines().next().unwrap_or_default();
        let _ = writeln!(out, "  {}  {}: {first}", job.card_id, job.cli);
    }
    let mut tokens: BTreeMap<&str, u64> = BTreeMap::new();
    for job in &recent {
        let used = job.usage.input_tokens.unwrap_or(0) + job.usage.output_tokens.unwrap_or(0);
        *tokens.entry(&job.cli).or_default() += used;
    }
    for (cli, used) in tokens {
        let _ = writeln!(out, "tokens reported by {cli}: {used}");
    }
    out
}
