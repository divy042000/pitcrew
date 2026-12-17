//! A worker from another vendor reviews a finished change.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{card, project, writer};
use pitcrew::inbox;
use pitcrew::jobs::{Approver, JobError, JobManager};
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
    assert!(jobs.apply(review.id, Approver::Hub).await.is_err());
}

/// A card whose change spans two folders, so it is rated medium risk.
fn spread(id: &str) -> pitcrew_core::TaskCard {
    card(id, "git cat-file -e HEAD:src/a.txt")
}

fn spreading(name: &str) -> FakeRunner {
    let mut fake = FakeRunner::succeeding(name, "wrote two files");
    fake.writes = vec![
        ("src/a.txt".into(), "a\n".into()),
        ("tests/a.txt".into(), "a\n".into()),
    ];
    fake
}

#[tokio::test(flavor = "multi_thread")]
async fn a_medium_change_needs_another_vendors_approval_before_the_hub_merges() {
    let verdict = r#"{"approve": true, "reasons": ["fine"]}"#;
    let (_dir, jobs) = project("", vec![spreading("codex"), reviewer(verdict)]);
    jobs.create_card(&spread("M-1")).unwrap();
    let id = jobs.delegate("M-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(
        jobs.result(id).unwrap().risk,
        Some(pitcrew_core::Risk::Medium)
    );

    let refused = jobs.apply(id, Approver::Hub).await.unwrap_err();
    assert!(refused.to_string().contains("another vendor"), "{refused}");

    let review = jobs.review(id, "agy", None).unwrap();
    jobs.wait(review.id, WAIT).await.unwrap();
    jobs.apply(id, Approver::Hub).await.unwrap();
    assert_eq!(jobs.result(id).unwrap().status, JobStatus::Merged);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hub_cannot_merge_a_rejected_change_but_the_founder_can() {
    let verdict = r#"{"approve": false, "reasons": ["wrong approach"]}"#;
    let (dir, jobs) = project("", vec![writer("codex"), reviewer(verdict)]);
    let id = finished(&jobs).await;
    let review = jobs.review(id, "agy", None).unwrap();
    jobs.wait(review.id, WAIT).await.unwrap();

    let refused = jobs.apply(id, Approver::Hub).await.unwrap_err();
    assert!(refused.to_string().contains("wrong approach"), "{refused}");

    jobs.apply(id, Approver::Founder).await.unwrap();
    assert_eq!(jobs.result(id).unwrap().status, JobStatus::Merged);
    assert!(dir.path().join("out.txt").exists());
    let log = std::fs::read_to_string(
        std::fs::read_dir(dir.path().join(".pitcrew/logs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
            .unwrap(),
    )
    .unwrap();
    assert!(log.contains("founder_override"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_later_rejection_blocks_a_change_an_earlier_review_approved() {
    let approve = r#"{"approve": true, "reasons": []}"#;
    let config = "[runners.other]\nenabled = true\ncommand = [\"x\"]\nvendor = \"acme\"\n";
    let rejecting = FakeRunner::succeeding(
        "other",
        "No.\n{\"approve\": false, \"reasons\": [\"breaks the contract\"]}",
    );
    let (_dir, jobs) = project(
        config,
        vec![spreading("codex"), reviewer(approve), rejecting],
    );
    jobs.create_card(&spread("M-2")).unwrap();
    let id = jobs.delegate("M-2", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();

    let first = jobs.review(id, "agy", None).unwrap();
    jobs.wait(first.id, WAIT).await.unwrap();
    assert_eq!(jobs.result(id).unwrap().status, JobStatus::Approved);
    let second = jobs.review(id, "other", None).unwrap();
    jobs.wait(second.id, WAIT).await.unwrap();

    let result = jobs.result(id).unwrap();
    assert_eq!(result.reviews.len(), 2);
    let refused = jobs.apply(id, Approver::Hub).await.unwrap_err();
    assert!(
        refused.to_string().contains("breaks the contract"),
        "{refused}"
    );
}

fn prompts(fake: &FakeRunner) -> Vec<String> {
    fake.requests
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.prompt.clone())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_is_told_what_the_reviewer_said() {
    let verdict = r#"{"approve": false, "reasons": ["use the existing helper"]}"#;
    let author = writer("codex");
    let (_dir, jobs) = project("", vec![author.clone(), reviewer(verdict)]);
    let id = finished(&jobs).await;
    let review = jobs.review(id, "agy", None).unwrap();
    jobs.wait(review.id, WAIT).await.unwrap();

    let retry = jobs.redelegate(id, "codex", None).unwrap();
    assert_eq!(retry.attempt, 2);
    jobs.wait(retry.id, WAIT).await.unwrap();
    let seen = prompts(&author);
    assert_eq!(seen.len(), 2);
    assert!(!seen[0].contains("previous attempt"));
    assert!(
        seen[1].contains("A previous attempt was not accepted"),
        "{}",
        seen[1]
    );
    assert!(seen[1].contains("use the existing helper"), "{}", seen[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_a_failed_check_is_told_which_command_failed() {
    let author = writer("codex");
    let (_dir, jobs) = project("", vec![author.clone()]);
    jobs.create_card(&card("F-1", "git cat-file -e HEAD:absent.txt"))
        .unwrap();
    let id = jobs.delegate("F-1", "codex", None).unwrap().id;
    assert_eq!(jobs.wait(id, WAIT).await.unwrap().status, JobStatus::Failed);

    let retry = jobs.redelegate(id, "codex", None).unwrap();
    jobs.wait(retry.id, WAIT).await.unwrap();
    let seen = prompts(&author);
    assert!(seen[1].contains("absent.txt` failed"), "{}", seen[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_rejected_or_failed_job_can_be_retried() {
    let (_dir, jobs) = project("", vec![writer("codex")]);
    let id = finished(&jobs).await;
    let error = jobs.redelegate(id, "codex", None).unwrap_err();
    assert!(
        error.to_string().contains("only a rejected or failed"),
        "{error}"
    );
}
