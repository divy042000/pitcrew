//! A merged change can be taken back out, and the card is then open again.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::process::Command;
use std::time::Duration;

use common::{card, project, writer};
use pitcrew::jobs::Approver;
use pitcrew_core::JobStatus;

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn undoing_a_merge_removes_the_change_and_keeps_history() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("U-1", CHECK)).unwrap();
    let id = jobs.delegate("U-1", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
    jobs.apply(id, Approver::Founder).await.unwrap();
    assert!(dir.path().join("out.txt").exists());
    let before = git(dir.path(), &["rev-list", "--count", "HEAD"]);

    // What the merge brought in can still be read once the worktree is gone.
    assert!(jobs.diff(id, None).unwrap().contains("+hello"));

    let revert = jobs.undo(id).unwrap();
    assert!(!dir.path().join("out.txt").exists(), "the file is gone");
    assert_eq!(git(dir.path(), &["rev-parse", "HEAD"]).trim(), revert);
    let after = git(dir.path(), &["rev-list", "--count", "HEAD"]);
    assert!(after.trim().parse::<u32>().unwrap() > before.trim().parse::<u32>().unwrap());
    assert!(git(dir.path(), &["log", "-1", "--format=%s"]).contains("undo U-1"));

    let job = jobs.wait(id, Duration::ZERO).await.unwrap();
    assert_eq!(job.status, JobStatus::Merged);
    assert_eq!(job.undone.as_deref(), Some(revert.as_str()));
    assert!(job.flagged.is_some(), "it counts against the CLI");
    assert!(jobs.undo(id).is_err(), "only once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_that_needed_an_undone_card_waits_again() {
    let (_dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("U-2", CHECK)).unwrap();
    let mut next = card("U-3", CHECK);
    next.depends_on = vec!["U-2".into()];
    jobs.create_card(&next).unwrap();
    let id = jobs.delegate("U-2", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    jobs.apply(id, Approver::Founder).await.unwrap();
    assert!(jobs.delegate("U-3", "codex", None).is_ok());

    jobs.undo(id).unwrap();
    let error = jobs.delegate("U-3", "codex", None).unwrap_err().to_string();
    assert!(error.contains("must be merged first"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_merged_change_can_be_undone_and_unsaved_work_blocks_it() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("U-4", CHECK)).unwrap();
    let id = jobs.delegate("U-4", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    assert!(jobs.undo(id).is_err(), "not merged yet");

    jobs.apply(id, Approver::Founder).await.unwrap();
    std::fs::write(dir.path().join("out.txt"), "my own edit\n").unwrap();
    let error = jobs.undo(id).unwrap_err().to_string();
    assert!(error.contains("uncommitted"), "{error}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out.txt")).unwrap(),
        "my own edit\n"
    );
}
