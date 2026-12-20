//! pitcrew runs the user's own program when something needs them.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project, writer};
use pitcrew_core::{Config, JobStatus, Risk};
use pitcrew_runners::FakeRunner;

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";

/// Notification settings that append to `sink` with pitcrew's own stand-in.
fn config(sink: &std::path::Path, on: &str) -> String {
    let program = env!("CARGO_BIN_EXE_pitcrew");
    format!(
        "[notify]\ncommand = [{program:?}, \"fake-notify\", {:?}]\non = {on}\n",
        sink.to_string_lossy()
    )
}

/// What was sent, once the background program has had time to write.
async fn sent(sink: &std::path::Path, lines: usize) -> String {
    for _ in 0..100 {
        let text = std::fs::read_to_string(sink).unwrap_or_default();
        if text.lines().count() >= lines {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    std::fs::read_to_string(sink).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_high_risk_change_waiting_for_the_founder_is_announced() {
    let sink = tempfile::tempdir().unwrap();
    let file = sink.path().join("sent.txt");
    let (_dir, jobs) = project(&config(&file, "[\"review\"]"), vec![writer("codex")]);
    let mut c = card("N-1", CHECK);
    c.risk = Risk::High;
    jobs.create_card(&c).unwrap();
    let id = jobs.delegate("N-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    let text = sent(&file, 1).await;
    assert!(
        text.starts_with("review | N-1 | pitcrew: N-1 by codex"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_chosen_events_are_sent() {
    let sink = tempfile::tempdir().unwrap();
    let file = sink.path().join("sent.txt");
    // A finished low-risk job is "done", which this setting leaves out; a
    // failed one is "failed", which it asks for.
    let (_dir, jobs) = project(
        &config(&file, "[\"failed\"]"),
        vec![
            writer("codex"),
            FakeRunner::succeeding("agy", "did nothing"),
        ],
    );
    jobs.create_card(&card("N-2", CHECK)).unwrap();
    jobs.create_card(&card("N-3", CHECK)).unwrap();
    let ok = jobs.delegate("N-2", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(ok, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
    let bad = jobs.delegate("N-3", "agy", None).unwrap().id;
    assert_eq!(
        jobs.wait(bad, WAIT).await.unwrap().status,
        JobStatus::Failed
    );
    let text = sent(&file, 1).await;
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.starts_with("failed | N-3 |"), "{text}");
}

#[test]
fn a_bad_notification_setting_is_explained() {
    let error = Config::from_toml("[notify]\non = [\"sometimes\"]\n")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("notify.on has `sometimes`") && error.contains("review"),
        "{error}"
    );
    let error = Config::from_toml("[notify]\ncommand = []\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("notify.command is empty"), "{error}");
    // Off unless a program is named.
    assert!(
        Config::from_toml("")
            .unwrap()
            .config
            .notify
            .command
            .is_none()
    );
}
