//! Runs the real Antigravity CLI. These use your account's quota, so they are
//! ignored unless asked for:
//!
//! ```text
//! PITCREW_AGY_PATH=/path/to/agy cargo test -p pitcrew --test live_agy -- --ignored --nocapture --test-threads=1
//! ```

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::{Duration, Instant};

use common::{card, project_with};
use pitcrew::commands;
use pitcrew::jobs::{Approver, JobManager};
use pitcrew_core::{Job, JobStatus};
use pitcrew_store::{Store, now_ms};

const WAIT: Duration = Duration::from_secs(600);
const CHECK: &str = "git cat-file -e HEAD:out.txt";
/// The cheapest Hydrogen setting.
const MODEL: &str = "gemini-4-hydrogen-low";

fn agy() -> Option<String> {
    std::env::var("PITCREW_AGY_PATH").ok()
}

fn project(path: &str, extra: &str) -> (tempfile::TempDir, std::sync::Arc<JobManager>) {
    let config = format!("[runners.agy]\npath = {path:?}\n{extra}");
    project_with(&config, commands::runners)
}

/// Waits until the job is no longer queued or running.
async fn settled(jobs: &JobManager, id: ulid::Ulid) -> Job {
    jobs.wait(id, WAIT).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses a real Antigravity account"]
async fn agy_does_a_card_and_the_founder_can_merge_and_undo_it() {
    let Some(path) = agy() else { return };
    let (dir, jobs) = project(&path, "");
    jobs.create_card(&card("L-1", CHECK)).unwrap();
    let started = Instant::now();
    let id = jobs.delegate("L-1", "agy", Some(MODEL.into())).unwrap().id;
    let job = settled(&jobs, id).await;
    eprintln!(
        "LIVE card=L-1 status={:?} wall_s={:.1} input={:?} output={:?} cache={:?}",
        job.status,
        started.elapsed().as_secs_f64(),
        job.usage.input_tokens,
        job.usage.output_tokens,
        job.usage.cache_read_tokens,
    );
    assert_eq!(job.status, JobStatus::Succeeded, "{:?}", job.summary);
    assert!(job.usage.input_tokens.unwrap_or(0) > 0, "usage was read");
    assert!(job.session_id.is_some(), "the conversation id was kept");
    assert!(jobs.diff(id, None).unwrap().contains("out.txt"));

    jobs.apply(id, Approver::Founder).await.unwrap();
    assert!(dir.path().join("out.txt").exists());
    jobs.undo(id).unwrap();
    assert!(!dir.path().join("out.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses a real Antigravity account"]
async fn a_wrong_model_fails_the_job_with_the_models_list() {
    let Some(path) = agy() else { return };
    let (_dir, jobs) = project(&path, "");
    jobs.create_card(&card("L-2", CHECK)).unwrap();
    let id = jobs
        .delegate("L-2", "agy", Some("no-such-model".into()))
        .unwrap()
        .id;
    let job = settled(&jobs, id).await;
    assert_eq!(job.status, JobStatus::Failed);
    let summary = job.summary.unwrap_or_default();
    assert!(summary.contains("not recognized"), "{summary}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses a real Antigravity account"]
async fn a_job_a_stopped_pitcrew_left_behind_is_finished_by_agy() {
    let Some(path) = agy() else { return };
    let (dir, jobs) = project(&path, "");
    jobs.create_card(&card("L-3", CHECK)).unwrap();
    // As if pitcrew had been killed five minutes ago, right after queueing it.
    let mut left = Job::new("L-3", "agy", 1);
    left.model = Some(MODEL.into());
    left.created_ms = now_ms() - 5 * 60_000;
    Store::open(&dir.path().join(".pitcrew/pitcrew.db"))
        .unwrap()
        .insert(&left)
        .unwrap();
    assert_eq!(jobs.resume_paused().unwrap(), 1);
    let deadline = Instant::now() + WAIT;
    loop {
        let job = settled(&jobs, left.id).await;
        if job.status == JobStatus::Succeeded {
            break;
        }
        if job.status == JobStatus::Failed {
            // A small model sometimes stops without writing the file. That is the
            // model, not pitcrew; what matters is that the job ended and says why.
            let summary = job.summary.unwrap_or_default();
            eprintln!("LIVE the model stopped early: {summary}");
            assert!(summary.contains("pitcrew:"), "{summary}");
            break;
        }
        assert!(Instant::now() < deadline, "{job:?}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_path_says_where_to_set_the_right_one() {
    let (_dir, jobs) = project("no/such/agy", "");
    jobs.create_card(&card("L-4", CHECK)).unwrap();
    let id = jobs.delegate("L-4", "agy", Some(MODEL.into())).unwrap().id;
    let job = settled(&jobs, id).await;
    assert_eq!(job.status, JobStatus::Failed);
    assert!(job.summary.unwrap_or_default().contains("runners.agy.path"));
}
