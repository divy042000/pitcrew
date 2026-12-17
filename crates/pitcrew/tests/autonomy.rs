//! Trusted kinds of work merge themselves; everything else waits.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::time::Duration;

use common::{card, project, writer};
use pitcrew::charter;
use pitcrew::inbox;
use pitcrew_core::{CardKind, JobStatus, TaskCard};
use pitcrew_runners::FakeRunner;
use pitcrew_store::JobFilter;

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";
const TRUST_TESTS: &str = "[charter.autonomy]\ntests = \"L2\"\n";

fn tests_card(id: &str) -> TaskCard {
    let mut c = card(id, CHECK);
    c.kind = CardKind::Tests;
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trusted_low_risk_change_merges_by_itself() {
    let (dir, jobs) = project(TRUST_TESTS, vec![writer("codex")]);
    charter::approve(dir.path()).unwrap();
    jobs.create_card(&tests_card("A-1")).unwrap();
    let id = jobs.delegate("A-1", "codex", None).unwrap().id;
    let job = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(job.status, JobStatus::Merged, "{:?}", job.summary);
    assert!(dir.path().join("out.txt").exists());
    let all = jobs.list(&JobFilter::default()).unwrap();
    assert_eq!(inbox::waiting(&all).len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_approved_charter_the_change_waits() {
    let (dir, jobs) = project(TRUST_TESTS, vec![writer("codex")]);
    jobs.create_card(&tests_card("A-2")).unwrap();
    let id = jobs.delegate("A-2", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
    assert!(!dir.path().join("out.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_charter_edited_after_approval_stops_autonomy() {
    let (dir, jobs) = project(TRUST_TESTS, vec![writer("codex")]);
    charter::approve(dir.path()).unwrap();
    let file = dir.path().join("pitcrew.toml");
    fs::write(&file, format!("{TRUST_TESTS}# widened later\n")).unwrap();
    // Even approving the new text doesn't help the process that started earlier.
    charter::approve(dir.path()).unwrap();
    jobs.create_card(&tests_card("A-3")).unwrap();
    let id = jobs.delegate("A-3", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_medium_risk_change_still_waits() {
    let mut fake = FakeRunner::succeeding("codex", "wrote two files");
    fake.writes = vec![
        ("src/a.txt".into(), "a\n".into()),
        ("tests/a.txt".into(), "a\n".into()),
    ];
    let (dir, jobs) = project(TRUST_TESTS, vec![fake]);
    charter::approve(dir.path()).unwrap();
    let mut c = card("A-4", "git cat-file -e HEAD:src/a.txt");
    c.kind = CardKind::Tests;
    jobs.create_card(&c).unwrap();
    let id = jobs.delegate("A-4", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn other_kinds_stay_at_level_one() {
    let (dir, jobs) = project(TRUST_TESTS, vec![writer("codex")]);
    charter::approve(dir.path()).unwrap();
    // The default kind is a feature, which isn't trusted.
    jobs.create_card(&card("A-5", CHECK)).unwrap();
    let id = jobs.delegate("A-5", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn proposal_only_kinds_cannot_be_delegated() {
    let (_dir, jobs) = project(
        "[charter.autonomy]\nchore = \"L0\"\n",
        vec![writer("codex")],
    );
    let mut c = card("A-6", CHECK);
    c.kind = CardKind::Chore;
    jobs.create_card(&c).unwrap();
    let error = jobs.delegate("A-6", "codex", None).unwrap_err();
    assert!(error.to_string().contains("L0"), "{error}");
}
