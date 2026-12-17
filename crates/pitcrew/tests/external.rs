//! Any program that speaks the line protocol can be a worker.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project_with};
use pitcrew::commands;
use pitcrew_core::JobStatus;

const WAIT: Duration = Duration::from_secs(60);
/// Succeeds only if the worker's file is there.
const CHECK: &str = "git cat-file -e HEAD:out.txt";

/// Configuration for a worker that runs pitcrew's own stand-in.
fn config(arguments: &[&str]) -> String {
    let mut command = vec![env!("CARGO_BIN_EXE_pitcrew"), "fake-worker"];
    command.extend_from_slice(arguments);
    format!("[runners.ext]\nenabled = true\ncommand = {command:?}\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_external_runner_does_a_card() {
    let (_dir, jobs) = project_with(&config(&["--write", "out.txt"]), commands::runners);
    jobs.create_card(&card("E-1", CHECK)).unwrap();
    let id = jobs.delegate("E-1", "ext", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
    let result = jobs.result(id).unwrap();
    assert_eq!(result.summary.as_deref(), Some("done"));
    assert_eq!(result.usage.input_tokens, Some(10));
    assert!(jobs.diff(id, None).unwrap().contains("+hello"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runner_that_writes_nothing_fails_the_card() {
    let (_dir, jobs) = project_with(&config(&[]), commands::runners);
    jobs.create_card(&card("E-2", CHECK)).unwrap();
    let id = jobs.delegate("E-2", "ext", None).unwrap().id;
    assert_eq!(jobs.wait(id, WAIT).await.unwrap().status, JobStatus::Failed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_program_is_reported_with_a_fix() {
    let config = "[runners.ext]\nenabled = true\ncommand = [\"no-such-program-pitcrew\"]\n";
    let (_dir, jobs) = project_with(config, commands::runners);
    jobs.create_card(&card("E-3", CHECK)).unwrap();
    let id = jobs.delegate("E-3", "ext", None).unwrap().id;
    let job = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(job.status, JobStatus::Failed);
    let summary = job.summary.unwrap_or_default();
    assert!(summary.contains("runners.ext.command"), "{summary}");
}
