//! An epic that keeps failing pauses itself.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project};
use pitcrew::breaker;
use pitcrew_core::{JobStatus, TaskCard};
use pitcrew_runners::FakeRunner;

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";

fn in_epic(id: &str, epic: &str) -> TaskCard {
    let mut c = card(id, CHECK);
    c.epic = Some(epic.into());
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn three_failures_pause_the_epic_until_unpaused() {
    // The worker does nothing, so every card's check fails.
    let (dir, jobs) = project("", vec![FakeRunner::succeeding("codex", "nothing")]);
    for id in ["e-1", "e-2", "e-3", "e-4"] {
        jobs.create_card(&in_epic(id, "orders")).unwrap();
    }
    jobs.create_card(&in_epic("other-1", "billing")).unwrap();

    for id in ["e-1", "e-2", "e-3"] {
        let job = jobs.delegate(id, "codex", None).unwrap();
        assert_eq!(
            jobs.wait(job.id, WAIT).await.unwrap().status,
            JobStatus::Failed
        );
    }
    assert_eq!(breaker::paused(dir.path()).unwrap(), ["orders"]);

    let error = jobs.delegate("e-4", "codex", None).unwrap_err();
    assert!(
        error.to_string().contains("pitcrew unpause orders"),
        "{error}"
    );
    // Another epic is not affected.
    assert!(jobs.delegate("other-1", "codex", None).is_ok());

    assert!(breaker::unpause(dir.path(), "orders").unwrap());
    assert!(jobs.delegate("e-4", "codex", None).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_without_an_epic_is_not_paused_by_the_breaker() {
    // It has its own ladder of engineer levels instead.
    let (dir, jobs) = project("", vec![FakeRunner::succeeding("codex", "nothing")]);
    jobs.create_card(&card("solo", CHECK)).unwrap();
    for _ in 0..4 {
        let job = jobs.delegate("solo", "codex", None).unwrap();
        jobs.wait(job.id, WAIT).await.unwrap();
    }
    assert_eq!(breaker::paused(dir.path()).unwrap().len(), 0);
}

#[test]
fn failures_older_than_a_day_do_not_pause_anything() {
    let dir = tempfile::tempdir().unwrap();
    let day = 24 * 60 * 60 * 1000;
    for at in [1, 2] {
        assert!(!breaker::strike(dir.path(), "old", "x", at).unwrap());
    }
    // Four days later, the old two are forgotten: this is only the first of a new run.
    assert!(!breaker::strike(dir.path(), "old", "x", 4 * day).unwrap());
    assert_eq!(breaker::paused(dir.path()).unwrap().len(), 0);
}
