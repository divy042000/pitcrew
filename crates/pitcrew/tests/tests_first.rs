//! QA writes a card's tests before the code.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project};
use pitcrew_core::{JobStatus, Purpose, TaskCard};
use pitcrew_runners::FakeRunner;

const WAIT: Duration = Duration::from_secs(30);

fn with_tests(id: &str) -> TaskCard {
    // Tests can't pass before the code exists, so the card's own check is
    // never run for a tests job; this one would fail if it were.
    let mut c = card(id, "git cat-file -e HEAD:absent.txt");
    c.frozen_tests = vec!["tests/a.txt".into()];
    c
}

fn qa(files: &[&str]) -> FakeRunner {
    let mut fake = FakeRunner::succeeding("codex", "wrote the tests");
    fake.writes = files
        .iter()
        .map(|f| ((*f).into(), "test\n".into()))
        .collect();
    fake
}

#[tokio::test(flavor = "multi_thread")]
async fn qa_writes_the_frozen_tests() {
    let (_dir, jobs) = project("", vec![qa(&["tests/a.txt"])]);
    jobs.create_card(&with_tests("T-1")).unwrap();
    let job = jobs.write_tests("T-1", "codex", None).unwrap();
    assert_eq!(job.purpose, Purpose::Tests);
    let done = jobs.wait(job.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.summary);
    assert!(jobs.diff(job.id, None).unwrap().contains("+test"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tests_job_may_write_nothing_else() {
    let (_dir, jobs) = project("", vec![qa(&["tests/a.txt", "src/lib.txt"])]);
    jobs.create_card(&with_tests("T-2")).unwrap();
    let job = jobs.write_tests("T-2", "codex", None).unwrap();
    let done = jobs.wait(job.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Failed);
    let summary = done.summary.unwrap();
    assert!(summary.contains("only write their test files"), "{summary}");
    assert!(summary.contains("src/lib.txt"), "{summary}");
}

#[tokio::test(flavor = "multi_thread")]
async fn writing_no_test_file_fails() {
    let (_dir, jobs) = project("", vec![qa(&[])]);
    jobs.create_card(&with_tests("T-3")).unwrap();
    let job = jobs.write_tests("T-3", "codex", None).unwrap();
    let done = jobs.wait(job.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Failed);
    assert_eq!(done.summary.as_deref(), Some("no test file was written"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_without_frozen_tests_is_refused() {
    let (_dir, jobs) = project("", vec![qa(&[])]);
    jobs.create_card(&card("T-4", "git cat-file -e HEAD:out.txt"))
        .unwrap();
    let error = jobs.write_tests("T-4", "codex", None).unwrap_err();
    assert!(error.to_string().contains("frozen_tests"), "{error}");
}

fn coder(name: &str, extra: &[(&str, &str)]) -> FakeRunner {
    let mut fake = FakeRunner::succeeding(name, "built it");
    fake.writes = vec![("out.txt".into(), "hello\n".into())];
    fake.writes
        .extend(extra.iter().map(|(p, t)| ((*p).into(), (*t).into())));
    fake
}

/// A card whose check passes once `out.txt` exists, with its tests frozen.
fn buildable(id: &str) -> TaskCard {
    let mut c = card(id, "git cat-file -e HEAD:out.txt");
    c.frozen_tests = vec!["tests/a.txt".into()];
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn the_code_waits_for_the_tests() {
    let (_dir, jobs) = project("", vec![qa(&["tests/a.txt"]), coder("agy", &[])]);
    jobs.create_card(&buildable("B-1")).unwrap();
    let error = jobs.delegate("B-1", "agy", None).unwrap_err();
    assert!(error.to_string().contains("write_tests"), "{error}");

    // Written but not merged is still too early.
    let tests = jobs.write_tests("B-1", "codex", None).unwrap();
    jobs.wait(tests.id, WAIT).await.unwrap();
    assert!(jobs.delegate("B-1", "agy", None).is_err());

    jobs.apply(tests.id, pitcrew::jobs::Approver::Hub)
        .await
        .unwrap();
    let build = jobs.delegate("B-1", "agy", None).unwrap();
    let done = jobs.wait(build.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.summary);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_coder_cannot_change_the_frozen_tests() {
    let config = "[runners.cheat]\nenabled = true\ncommand = [\"x\"]\n";
    let cheat = coder("cheat", &[("tests/a.txt", "weakened\n")]);
    let (_dir, jobs) = project(config, vec![qa(&["tests/a.txt"]), cheat]);
    jobs.create_card(&buildable("B-2")).unwrap();
    let tests = jobs.write_tests("B-2", "codex", None).unwrap();
    jobs.wait(tests.id, WAIT).await.unwrap();
    jobs.apply(tests.id, pitcrew::jobs::Approver::Hub)
        .await
        .unwrap();

    let build = jobs.delegate("B-2", "cheat", None).unwrap();
    let done = jobs.wait(build.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Failed);
    let summary = done.summary.unwrap();
    assert!(
        summary.contains("changed frozen tests: tests/a.txt"),
        "{summary}"
    );
}
