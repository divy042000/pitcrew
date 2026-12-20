//! Work that a stopped pitcrew left behind is picked up again.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project, writer};
use pitcrew_core::{Job, JobStatus};
use pitcrew_store::{Store, now_ms};

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";

fn store(dir: &tempfile::TempDir) -> Store {
    Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap()
}

/// A job that was running, last heard from `silent_ms` ago.
fn left_running(card_id: &str, silent_ms: u64) -> Job {
    let mut job = Job::new(card_id, "codex", 1);
    job.status = JobStatus::Running;
    job.created_ms = now_ms() - silent_ms;
    job.heartbeat_ms = now_ms() - silent_ms;
    job
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_left_running_by_a_stopped_pitcrew_is_finished() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("K-1", CHECK)).unwrap();
    let job = left_running("K-1", 5 * 60_000);
    store(&dir).insert(&job).unwrap();

    assert_eq!(jobs.resume_paused().unwrap(), 1);
    until(&jobs, job.id, JobStatus::Succeeded).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_was_seen_a_moment_ago_is_left_alone() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("K-2", CHECK)).unwrap();
    // Another pitcrew on this project may be running it right now.
    let job = left_running("K-2", 2_000);
    store(&dir).insert(&job).unwrap();

    assert_eq!(jobs.resume_paused().unwrap(), 0);
    let now = store(&dir).get(job.id).unwrap();
    assert_eq!(now.status, JobStatus::Running);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_never_started_is_started() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("K-3", CHECK)).unwrap();
    let mut job = Job::new("K-3", "codex", 1);
    job.created_ms = now_ms() - 5 * 60_000;
    store(&dir).insert(&job).unwrap();

    assert_eq!(jobs.resume_paused().unwrap(), 1);
    until(&jobs, job.id, JobStatus::Succeeded).await;
}

/// Waits until the job has the wanted status; a paused job is not yet done.
async fn until(jobs: &pitcrew::jobs::JobManager, id: ulid::Ulid, wanted: JobStatus) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let job = jobs.wait(id, Duration::ZERO).await.unwrap();
        if job.status == wanted {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "{job:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
