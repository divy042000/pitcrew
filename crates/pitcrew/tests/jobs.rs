//! A card goes through a job to a merged change.

mod common;

use std::fs;
use std::time::Duration;

use common::{card, project, slow, writer};
use pitcrew::jobs::JobError;
use pitcrew_core::JobStatus;
use pitcrew_store::JobFilter;

const WAIT: Duration = Duration::from_secs(30);
/// Succeeds only if the worker's file is there.
const CHECK: &str = "git cat-file -e HEAD:out.txt";

#[tokio::test(flavor = "multi_thread")]
async fn card_to_merged_change() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );

    let result = jobs.result(id).unwrap();
    assert_eq!(result.summary.as_deref(), Some("I created out.txt"));
    assert_eq!(result.diffstat, Some((1, 1, 0)));
    assert_eq!(result.acceptance[0].exit, Some(0));
    assert!(jobs.diff(id, None).unwrap().contains("+hello"));
    assert!(
        !dir.path().join("out.txt").exists(),
        "nothing merges before approval"
    );

    jobs.apply(id).unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("out.txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(jobs.result(id).unwrap().status, JobStatus::Merged);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_command_fails_the_job_and_shows_its_output() {
    let (_dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("C-2", "git cat-file -e HEAD:absent.txt"))
        .unwrap();
    let id = jobs.delegate("C-2", "codex", None).unwrap().id;
    assert_eq!(jobs.wait(id, WAIT).await.unwrap().status, JobStatus::Failed);
    let result = jobs.result(id).unwrap();
    assert_eq!(result.acceptance[0].exit, Some(128));
    assert!(
        result.acceptance[0].tail.contains("absent.txt"),
        "{}",
        result.acceptance[0].tail
    );
    assert!(matches!(jobs.apply(id), Err(JobError::State(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn dependencies_and_busy_cards_are_respected_and_jobs_can_be_cancelled() {
    let (_dir, jobs) = project("", vec![slow("codex")]);
    jobs.create_card(&card("C-3", CHECK)).unwrap();
    let mut later = card("C-4", CHECK);
    later.depends_on = vec!["C-3".into()];
    jobs.create_card(&later).unwrap();

    assert!(matches!(
        jobs.delegate("C-4", "codex", None),
        Err(JobError::State(_))
    ));
    let id = jobs.delegate("C-3", "codex", None).unwrap().id;
    assert!(matches!(
        jobs.delegate("C-3", "codex", None),
        Err(JobError::State(_))
    ));
    jobs.cancel(id).unwrap();
    assert_eq!(
        jobs.wait(id, WAIT).await.unwrap().status,
        JobStatus::Cancelled
    );
    assert_eq!(jobs.list(&JobFilter::default()).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn workers_that_may_not_be_used_are_refused() {
    let (_dir, jobs) = project("", vec![writer("claude"), writer("codex")]);
    jobs.create_card(&card("C-5", CHECK)).unwrap();
    // Claude is the hub by default, and agy isn't registered here.
    for cli in ["claude", "agy"] {
        assert!(
            matches!(jobs.delegate("C-5", cli, None), Err(JobError::Runner(_))),
            "{cli}"
        );
    }
    assert!(matches!(
        jobs.delegate("../x", "codex", None),
        Err(JobError::Card(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn redacted_logs_hold_no_text() {
    let (dir, jobs) = project("[logs]\nredact = true", vec![writer("codex")]);
    jobs.create_card(&card("C-6", CHECK)).unwrap();
    let id = jobs.delegate("C-6", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    let logs = dir.path().join(".pitcrew/logs");
    let text: String = fs::read_dir(logs)
        .unwrap()
        .map(|f| fs::read_to_string(f.unwrap().path()).unwrap())
        .collect();
    assert!(text.contains("redacted"));
    assert!(
        !text.contains("I created") && !text.contains("Create out.txt"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_outside_the_allow_list_are_refused() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    for bad in ["git push", "git cat-file -e HEAD && git push"] {
        let refused = jobs.create_card(&card("C-9", bad));
        assert!(matches!(refused, Err(JobError::Card(_))), "{bad}");
    }
    // Editing the saved card doesn't get round the check.
    jobs.create_card(&card("C-9", CHECK)).unwrap();
    let path = dir.path().join(".pitcrew/brain/cards/C-9.json");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace(CHECK, "git push");
    fs::write(&path, edited).unwrap();
    let refused = jobs.delegate("C-9", "codex", None);
    assert!(matches!(refused, Err(JobError::Card(_))));
    assert_eq!(jobs.list(&JobFilter::default()).unwrap().len(), 0);
}
