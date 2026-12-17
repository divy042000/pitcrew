//! A worker from another vendor reviews a finished change.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{card, project, writer};
use pitcrew::inbox;
use pitcrew::jobs::{JobError, JobManager};
use pitcrew_core::{JobStatus, Purpose};
use pitcrew_runners::FakeRunner;
use pitcrew_store::JobFilter;
use ulid::Ulid;

const WAIT: Duration = Duration::from_secs(30);
/// Succeeds only if the worker's file is there.
const CHECK: &str = "git cat-file -e HEAD:out.txt";

fn reviewer(verdict: &str) -> FakeRunner {
    FakeRunner::succeeding("agy", format!("I read the diff.\n{verdict}"))
}

/// A finished job by codex on card `C-1`.
async fn finished(jobs: &Arc<JobManager>) -> Ulid {
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    let job = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(job.status, JobStatus::Succeeded);
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reviewer_from_another_vendor_approves() {
    let verdict = r#"{"approve": true, "reasons": ["does what it says"]}"#;
    let (_dir, jobs) = project("", vec![writer("codex"), reviewer(verdict)]);
    let id = finished(&jobs).await;

    let review = jobs.review(id, "agy", None).unwrap();
    assert_eq!(review.purpose, Purpose::Review);
    let done = jobs.wait(review.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded);

    let result = jobs.result(id).unwrap();
    assert_eq!(result.status, JobStatus::Approved);
    let [answer] = result.reviews.as_slice() else {
        panic!("{:?}", result.reviews);
    };
    assert_eq!((answer.vendor.as_str(), answer.approve), ("google", true));
    assert_eq!(answer.reasons, ["does what it says"]);

    // The review is not a change waiting for the founder.
    let all = jobs.list(&JobFilter::default()).unwrap();
    assert_eq!(inbox::waiting(&all).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_same_vendor_reviewer_is_refused() {
    let config = "[runners.codex2]\nenabled = true\ncommand = [\"x\"]\nvendor = \"openai\"\n";
    let (_dir, jobs) = project(
        config,
        vec![writer("codex"), FakeRunner::succeeding("codex2", "ok")],
    );
    let id = finished(&jobs).await;
    let error = jobs.review(id, "codex2", None).unwrap_err();
    assert!(matches!(error, JobError::Runner(_)), "{error}");
    assert!(error.to_string().contains("same vendor"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_verdict_fails_the_review() {
    let (_dir, jobs) = project("", vec![writer("codex"), reviewer("Seems okay to me.")]);
    let id = finished(&jobs).await;
    let review = jobs.review(id, "agy", None).unwrap();
    let done = jobs.wait(review.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Failed);
    assert_eq!(
        done.summary.as_deref(),
        Some("the reviewer gave no verdict")
    );
    let result = jobs.result(id).unwrap();
    assert_eq!(result.status, JobStatus::Succeeded);
    assert_eq!(result.reviews.len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejection_marks_the_job_rejected() {
    let verdict = r#"{"approve": false, "reasons": ["touches the wrong file"]}"#;
    let (_dir, jobs) = project("", vec![writer("codex"), reviewer(verdict)]);
    let id = finished(&jobs).await;
    let review = jobs.review(id, "agy", None).unwrap();
    jobs.wait(review.id, WAIT).await.unwrap();
    let result = jobs.result(id).unwrap();
    assert_eq!(result.status, JobStatus::Rejected);
    assert_eq!(result.reviews[0].reasons, ["touches the wrong file"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_successful_build_can_be_reviewed() {
    let verdict = r#"{"approve": true, "reasons": []}"#;
    let (_dir, jobs) = project("", vec![writer("codex"), reviewer(verdict)]);
    let id = finished(&jobs).await;
    let review = jobs.review(id, "agy", None).unwrap();
    jobs.wait(review.id, WAIT).await.unwrap();
    // The review job itself can't be reviewed, nor merged.
    assert!(jobs.review(review.id, "agy", None).is_err());
    assert!(
        jobs.apply(review.id, pitcrew::jobs::Approver::Hub)
            .await
            .is_err()
    );
}
