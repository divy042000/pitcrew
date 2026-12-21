//! `pitcrew demo` makes a project, runs one card and leaves the change for you to merge.

// Test code: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use pitcrew::demo::{DemoOptions, prepare, run};
use pitcrew_core::JobStatus;
use pitcrew_runners::{FakeRunner, Runner};

fn quiet() -> DemoOptions {
    DemoOptions {
        model: None,
        open_browser: false,
        keep_open: false,
    }
}

#[test]
fn the_demo_project_is_a_git_repo_with_its_own_config() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("demo");
    prepare(&project, None).unwrap();
    let config = std::fs::read_to_string(project.join("pitcrew.toml")).unwrap();
    assert!(config.contains("allow = [\"git cat-file\"]"), "{config}");
    assert!(project.join(".pitcrew/brain/cards").is_dir());
    let log = std::process::Command::new("git")
        .arg("-C")
        .arg(&project)
        .args(["log", "--oneline"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&log.stdout).contains("demo project"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_demo_card_succeeds_and_waits_for_you_to_merge() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("demo");
    prepare(&project, None).unwrap();
    let mut worker = FakeRunner::succeeding("agy", "I created HELLO.txt");
    worker.writes = vec![("HELLO.txt".into(), "hello from pitcrew\n".into())];
    let workers: Vec<Arc<dyn Runner>> = vec![Arc::new(worker)];

    let mut out = Vec::new();
    let job = run(&project, "agy", workers, &quiet(), &mut out)
        .await
        .unwrap();
    let out = String::from_utf8(out).unwrap();

    assert_eq!(job.status, JobStatus::Succeeded, "{out}");
    assert!(out.contains("dashboard: http://127.0.0.1:"), "{out}");
    assert!(
        out.contains("check: git cat-file -e HEAD:HELLO.txt -> ok"),
        "{out}"
    );
    assert!(out.contains("Nothing is merged yet"), "{out}");
    assert!(
        !project.join("HELLO.txt").exists(),
        "nothing merges before you say so"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_writes_nothing_fails_the_demo_job() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("demo");
    prepare(&project, None).unwrap();
    let workers: Vec<Arc<dyn Runner>> = vec![Arc::new(FakeRunner::succeeding("agy", ""))];
    let mut out = Vec::new();
    let job = run(&project, "agy", workers, &quiet(), &mut out)
        .await
        .unwrap();
    assert_eq!(job.status, JobStatus::Failed);
}
