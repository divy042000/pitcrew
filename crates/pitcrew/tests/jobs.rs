//! A card goes through a job to a merged change.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::time::Duration;

use common::{card, project, slow, writer};
use pitcrew::inbox;
use pitcrew::jobs::{Approver, JobError, JobManager};
use pitcrew::map::ExplorationMap;
use pitcrew_core::ledger::summarize;
use pitcrew_core::{Event, Job, JobStatus, Risk, Usage};
use pitcrew_runners::FakeRunner;
use pitcrew_store::{JobFilter, Store};
use ulid::Ulid;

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

    let all = jobs.list(&JobFilter::default()).unwrap();
    assert_eq!(inbox::waiting(&all).len(), 1);
    assert!(inbox::digest(&all, 0, 0).starts_with("waiting for approval: 1"));
    jobs.apply(id, Approver::Hub).await.unwrap();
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
    assert!(matches!(
        jobs.apply(id, Approver::Hub).await,
        Err(JobError::State(_))
    ));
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

#[tokio::test(flavor = "multi_thread")]
async fn every_attempt_is_recorded_in_the_ledger() {
    let used = |mut fake: FakeRunner, tokens| {
        let usage = Usage {
            input_tokens: Some(tokens),
            ..Usage::default()
        };
        fake.events.insert(0, (Duration::ZERO, Event::Usage(usage)));
        fake
    };
    // `agy` changes nothing, so the check fails; `codex` writes the file.
    let lazy = used(FakeRunner::succeeding("agy", "did nothing"), 100);
    let (dir, jobs) = project("", vec![lazy, used(writer("codex"), 300)]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();

    let first = jobs.delegate("C-1", "agy", None).unwrap().id;
    assert_eq!(
        jobs.wait(first, WAIT).await.unwrap().status,
        JobStatus::Failed
    );
    let second = jobs.delegate("C-1", "codex", None).unwrap().id;
    jobs.wait(second, WAIT).await.unwrap();
    jobs.apply(second, Approver::Hub).await.unwrap();

    let entries = Store::open(&dir.path().join(".pitcrew/pitcrew.db"))
        .unwrap()
        .ledger()
        .unwrap();
    let seen: Vec<_> = entries
        .iter()
        .map(|e| (e.cli.as_str(), e.attempt, e.status, e.checked, e.tokens()))
        .collect();
    assert_eq!(
        seen,
        [
            ("agy", 1, JobStatus::Failed, true, Some(100)),
            ("codex", 2, JobStatus::Merged, true, Some(300)),
        ]
    );
    assert!(entries.iter().all(|e| e.usage.duration_ms.is_some()));
    assert_eq!(summarize(&entries)[1].tokens_per_accepted, Some(400));
}

/// Waits until the job has one of the wanted statuses.
async fn until(jobs: &JobManager, id: Ulid, wanted: JobStatus) -> Job {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let job = jobs.wait(id, Duration::ZERO).await.unwrap();
        if job.status == wanted {
            return job;
        }
        assert!(tokio::time::Instant::now() < deadline, "{job:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_usage_limit_pauses_the_job_and_it_resumes_on_the_same_session() {
    let mut fake = writer("codex");
    fake.limit_first = Some(Duration::from_secs(2));
    let requests = fake.requests.clone();
    let (dir, jobs) = project("", vec![fake]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    jobs.create_card(&card("C-2", CHECK)).unwrap();

    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    let paused = until(&jobs, id, JobStatus::Paused).await;
    assert!(paused.resume_at_ms.is_some());
    assert!(matches!(
        jobs.delegate("C-1", "codex", None),
        Err(JobError::State(_))
    ));
    // Another card for the same worker waits for the reset too.
    let other = jobs.delegate("C-2", "codex", None).unwrap().id;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(requests.lock().unwrap().len(), 1);

    let done = until(&jobs, id, JobStatus::Succeeded).await;
    until(&jobs, other, JobStatus::Succeeded).await;
    assert_eq!(done.pauses, 1);
    assert_eq!(done.cli, "codex");
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    let resumed = requests
        .iter()
        .find(|r| r.resume.as_deref() == Some("fake-session"))
        .unwrap();
    assert!(resumed.prompt.starts_with("Continue the task"));
    drop(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_job_can_be_cancelled_or_picked_up_later() {
    let mut fake = writer("codex");
    fake.limit_first = Some(Duration::from_secs(600));
    let (_dir, jobs) = project("", vec![fake]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    until(&jobs, id, JobStatus::Paused).await;
    jobs.cancel(id).unwrap();
    until(&jobs, id, JobStatus::Cancelled).await;

    // A job left paused by a process that has gone is picked up by the next one.
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("C-2", CHECK)).unwrap();
    let mut left = Job::new("C-2", "codex", 1);
    left.status = JobStatus::Paused;
    left.pauses = 1;
    Store::open(&dir.path().join(".pitcrew/pitcrew.db"))
        .unwrap()
        .insert(&left)
        .unwrap();
    assert_eq!(jobs.resume_paused().unwrap(), 1);
    until(&jobs, left.id, JobStatus::Succeeded).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_worker_touched_is_saved_in_the_brain() {
    let mut fake = writer("codex");
    let call = Event::ToolCall {
        tool: "read".into(),
        input: "a.txt".into(),
    };
    let change = Event::FileChange {
        path: "out.txt".into(),
    };
    fake.events.insert(0, (Duration::ZERO, change));
    fake.events.insert(0, (Duration::ZERO, call));
    let (dir, jobs) = project("", vec![fake]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();

    let path = dir
        .path()
        .join(format!(".pitcrew/brain/jobs/{id}/map.json"));
    let map = ExplorationMap::load(&path);
    assert!(map.files_changed.contains("out.txt"), "{map:?}");
    assert_eq!(map.tool_calls[0].tool, "read");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_formatter_stops_the_checks() {
    let config = "[verify]\nallow = [\"git cat-file\"]\nfmt = \"git cat-file -e HEAD:absent.txt\"";
    let (_dir, jobs) = project(config, vec![writer("codex")]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    assert_eq!(jobs.wait(id, WAIT).await.unwrap().status, JobStatus::Failed);
    let checks = jobs.result(id).unwrap().acceptance;
    assert_eq!(checks.len(), 1, "{checks:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_high_risk_change_needs_the_founder() {
    let mut fake = writer("codex");
    fake.writes
        .push(("Cargo.toml".into(), "[package]\n".into()));
    let (dir, jobs) = project("", vec![fake]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    let result = jobs.result(id).unwrap();
    assert_eq!(result.risk, Some(Risk::High), "{:?}", result.risk_reasons);

    let refused = jobs.apply(id, Approver::Hub).await.unwrap_err().to_string();
    assert!(refused.contains("Cargo.toml"), "{refused}");
    assert!(!dir.path().join("out.txt").exists());
    jobs.apply(id, Approver::Founder).await.unwrap();
    assert!(dir.path().join("out.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_breaks_the_full_suite_is_not_merged() {
    // The "suite" passes only while `out.txt` is absent.
    let config =
        "[verify]\nallow = [\"git cat-file\"]\nfull = \"git diff --exit-code HEAD~1 -- out.txt\"";
    let (dir, jobs) = project(config, vec![writer("codex")]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();

    let refused = jobs.apply(id, Approver::Hub).await.unwrap_err();
    assert!(refused.to_string().contains("not merged"), "{refused}");
    assert!(!dir.path().join("out.txt").exists());
    assert_eq!(jobs.result(id).unwrap().status, JobStatus::Succeeded);
    let trials = dir.path().join(".pitcrew/worktrees/_trial-C-1-1");
    assert!(!trials.exists(), "the trial copy was left behind");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_passes_the_full_suite_is_merged() {
    let config = "[verify]\nallow = [\"git cat-file\"]\nfull = \"git cat-file -e HEAD:out.txt\"";
    let (dir, jobs) = project(config, vec![writer("codex")]);
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    jobs.apply(id, Approver::Hub).await.unwrap();
    assert!(dir.path().join("out.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_a_forbidden_file_fails_the_job() {
    let (_dir, jobs) = project("", vec![writer("codex")]);
    let mut forbidding = card("C-1", CHECK);
    forbidding.do_not_change = vec!["out.txt".into()];
    jobs.create_card(&forbidding).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    assert_eq!(jobs.wait(id, WAIT).await.unwrap().status, JobStatus::Failed);
    let summary = jobs.result(id).unwrap().summary.unwrap();
    assert!(summary.contains("not to change: out.txt"), "{summary}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_job_starts_while_pitcrew_is_paused() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    let flag = dir.path().join(".pitcrew/paused");
    fs::write(&flag, "").unwrap();
    jobs.create_card(&card("C-1", CHECK)).unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    let held = jobs.wait(id, Duration::from_millis(600)).await.unwrap();
    assert_eq!(held.status, JobStatus::Queued);
    fs::remove_file(flag).unwrap();
    until(&jobs, id, JobStatus::Succeeded).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_board_and_summary_follow_the_work() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("B-1", CHECK)).unwrap();
    let id = jobs.delegate("B-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    let board = dir.path().join(".pitcrew/brain/board.json");
    let text = fs::read_to_string(&board).unwrap();
    assert!(text.contains("\"card_id\": \"B-1\""), "{text}");
    assert!(text.contains("\"status\": \"succeeded\""), "{text}");
    assert!(!dir.path().join(".pitcrew/brain/summaries/B-1.md").exists());

    jobs.apply(id, Approver::Hub).await.unwrap();
    let text = fs::read_to_string(&board).unwrap();
    assert!(text.contains("\"status\": \"merged\""), "{text}");
    let summary = fs::read_to_string(dir.path().join(".pitcrew/brain/summaries/B-1.md")).unwrap();
    assert!(summary.contains("Add a file"), "{summary}");
    assert!(summary.contains("- out.txt"), "{summary}");
    assert!(summary.contains("I created out.txt"), "{summary}");
}

/// The prompt the worker was given for a card whose title is "Add a file".
async fn prompt_with(config: &str) -> String {
    let author = writer("codex");
    let (dir, jobs) = project(config, vec![author.clone()]);
    let brain = dir.path().join(".pitcrew/brain");
    fs::write(brain.join("conventions.md"), "Use snake_case.").unwrap();
    fs::write(
        brain.join("notes.md"),
        "How to add a file: put it in out.txt.",
    )
    .unwrap();
    jobs.create_card(&card("P-1", CHECK)).unwrap();
    let id = jobs.delegate("P-1", "codex", None).unwrap().id;
    jobs.wait(id, WAIT).await.unwrap();
    let seen = author.requests.lock().unwrap();
    seen[0].prompt.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bundle_adds_search_hits_only_when_turned_on() {
    let plain = prompt_with("").await;
    assert!(plain.contains("Use snake_case."), "{plain}");
    assert!(!plain.contains("brain/notes.md"), "{plain}");

    let bundled = prompt_with("[brain]\nbundle = true\n").await;
    assert!(bundled.contains("Use snake_case."), "{bundled}");
    assert!(bundled.contains("--- brain/notes.md ---"), "{bundled}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tiny_budget_names_what_was_left_out() {
    let prompt = prompt_with("[brain]\nbundle = true\nbudget_tokens = 8\n").await;
    assert!(
        prompt.contains("More context exists that didn't fit"),
        "{prompt}"
    );
    assert!(prompt.contains("brain/notes.md"), "{prompt}");
}

fn log_text(dir: &std::path::Path) -> String {
    fs::read_dir(dir.join(".pitcrew/logs"))
        .unwrap()
        .map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
        .collect()
}

/// Commits a `docs/d.md` and a `src/a.txt` to the project.
fn add_files(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("docs/d.md"), "docs\n").unwrap();
    fs::write(dir.join("src/a.txt"), "a\n").unwrap();
    for args in [&["add", "-A"][..], &["commit", "-q", "-m", "files"]] {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(ok.success());
    }
}

const NEEDS_DOCS: &str = "[verify]\nallow = [\"git hash-object\"]\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_small_card_gets_a_sparse_checkout_that_widens_when_a_check_needs_more() {
    let config = format!("[brain]\nsparse_max_files = 2\n{NEEDS_DOCS}");
    let (dir, jobs) = project(&config, vec![writer("codex")]);
    add_files(dir.path());
    let mut c = card("W-1", "git hash-object docs/d.md");
    c.files_in_scope = vec!["src/a.txt".into()];
    jobs.create_card(&c).unwrap();
    let id = jobs.delegate("W-1", "codex", None).unwrap().id;
    let done = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.summary);
    assert!(log_text(dir.path()).contains("\"widened\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_setting_nothing_is_sparse_or_widened() {
    let (dir, jobs) = project(NEEDS_DOCS, vec![writer("codex")]);
    add_files(dir.path());
    let mut c = card("W-2", "git hash-object docs/d.md");
    c.files_in_scope = vec!["src/a.txt".into()];
    jobs.create_card(&c).unwrap();
    let id = jobs.delegate("W-2", "codex", None).unwrap().id;
    let done = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.summary);
    assert!(!log_text(dir.path()).contains("\"widened\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_that_is_not_about_a_missing_file_is_not_widened() {
    let config = format!("[brain]\nsparse_max_files = 2\n{NEEDS_DOCS}");
    let (dir, jobs) = project(&config, vec![writer("codex")]);
    add_files(dir.path());
    let mut c = card("W-3", "git hash-object src/a.txt out.txt");
    c.files_in_scope = vec!["src/a.txt".into()];
    jobs.create_card(&c).unwrap();
    let id = jobs.delegate("W-3", "codex", None).unwrap().id;
    // Both files exist (out.txt is the worker's), so this passes with no widening.
    let done = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.summary);
    assert!(!log_text(dir.path()).contains("\"widened\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_hit_is_learned_and_kept_across_restarts() {
    let mut fake = writer("codex");
    fake.limit_first = Some(Duration::from_secs(1));
    let (dir, jobs) = project("", vec![fake]);
    jobs.create_card(&card("L-1", CHECK)).unwrap();
    let id = jobs.delegate("L-1", "codex", None).unwrap().id;
    until(&jobs, id, JobStatus::Succeeded).await;
    drop(jobs);

    // A new process reads what the old one learned.
    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();
    let window = store.get_window("codex").unwrap().unwrap();
    assert_eq!(window.limit_samples, vec![1000.0]);
    assert_eq!(window.allowance(), Some(1000.0));
    assert!(store.get_window("claude").unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_weight_scales_what_is_counted() {
    let mut fake = writer("codex");
    fake.limit_first = Some(Duration::from_secs(1));
    let (dir, jobs) = project("[usage.weights]\n\"codex:big\" = 2.0\n", vec![fake]);
    jobs.create_card(&card("L-2", CHECK)).unwrap();
    let id = jobs
        .delegate("L-2", "codex", Some("big".to_string()))
        .unwrap()
        .id;
    until(&jobs, id, JobStatus::Succeeded).await;
    drop(jobs);
    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();
    assert_eq!(
        store.get_window("codex").unwrap().unwrap().limit_samples,
        vec![2000.0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_is_remembered_and_five_of_them_become_a_hint() {
    let (dir, jobs) = project("[brain]\nbundle = true\n", vec![writer("codex")]);
    let recipes = dir.path().join(".pitcrew/brain/recipes/feature.jsonl");
    let hint = "Similar cards were done by";
    for n in 1..=5 {
        let id = format!("H-{n}");
        let mut c = card(&id, "git cat-file -e HEAD:out.txt");
        c.files_in_scope = vec!["out.txt".into()];
        jobs.create_card(&c).unwrap();
        let job = jobs.delegate(&id, "codex", None).unwrap().id;
        jobs.wait(job, WAIT).await.unwrap();
        // The same file in every card would conflict, so merge before the next.
        jobs.apply(job, Approver::Founder).await.unwrap();
        // Take the file out again, or the next identical write would change nothing.
        for args in [
            vec!["rm", "-q", "out.txt"],
            vec!["commit", "-q", "-m", "reset"],
        ] {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .status()
                .unwrap();
            assert!(ok.success());
        }
        let lines = fs::read_to_string(&recipes).unwrap().lines().count();
        assert_eq!(lines, n);
    }
    // Worker prompts only mention it once there are five recipes.
    let author = writer("codex");
    let (second, other) = project("[brain]\nbundle = true\n", vec![author.clone()]);
    let brain = second.path().join(".pitcrew/brain/recipes");
    fs::create_dir_all(&brain).unwrap();
    fs::copy(&recipes, brain.join("feature.jsonl")).unwrap();
    other.create_card(&card("H-9", CHECK)).unwrap();
    let id = other.delegate("H-9", "codex", None).unwrap().id;
    other.wait(id, WAIT).await.unwrap();
    let seen = author.requests.lock().unwrap();
    assert!(seen[0].prompt.contains(hint), "{}", seen[0].prompt);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_changes_nothing_says_why_the_job_failed() {
    let (_dir, jobs) = project("", vec![FakeRunner::succeeding("codex", "")]);
    jobs.create_card(&card("F-9", "git cat-file -e HEAD:out.txt"))
        .unwrap();
    let id = jobs.delegate("F-9", "codex", None).unwrap().id;
    let job = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(job.status, JobStatus::Failed);
    let summary = job.summary.unwrap_or_default();
    assert!(summary.contains("changed no files"), "{summary}");
    assert!(
        summary.contains("git cat-file -e HEAD:out.txt"),
        "{summary}"
    );
    assert!(summary.contains("exit 128"), "{summary}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_declines_does_not_produce_a_successful_job() {
    // Recorded with real agy: told to edit a file it was not allowed to touch, it
    // declined and changed nothing. The check still passed, so the job looked done.
    let (_dir, jobs) = project(
        "",
        vec![FakeRunner::succeeding("codex", "I cannot do this task.")],
    );
    jobs.create_card(&card("F-10", "git cat-file -e HEAD"))
        .unwrap();
    let id = jobs.delegate("F-10", "codex", None).unwrap().id;
    let job = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(job.status, JobStatus::Failed);
    let summary = job.summary.unwrap_or_default();
    assert!(summary.contains("I cannot do this task."), "{summary}");
    assert!(summary.contains("nothing to merge"), "{summary}");
}

#[tokio::test(flavor = "multi_thread")]
async fn parallel_jobs_get_distinct_slots_and_started_ms() {
    let (_dir, jobs) = project("[runners.codex]\nmax_parallel = 2\n", vec![slow("codex")]);
    jobs.create_card(&card("S-1", CHECK)).unwrap();
    jobs.create_card(&card("S-2", CHECK)).unwrap();

    let first = jobs.delegate("S-1", "codex", None).unwrap().id;
    let second = jobs.delegate("S-2", "codex", None).unwrap().id;

    let a = until(&jobs, first, JobStatus::Running).await;
    let b = until(&jobs, second, JobStatus::Running).await;
    assert!(a.started_ms.is_some());
    assert!(b.started_ms.is_some());

    let mut slots = [a.slot.unwrap(), b.slot.unwrap()];
    slots.sort_unstable();
    assert_eq!(slots, [1, 2]);

    jobs.cancel(first).unwrap();
    jobs.cancel(second).unwrap();
    until(&jobs, first, JobStatus::Cancelled).await;
    until(&jobs, second, JobStatus::Cancelled).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn skills_reach_worktrees_but_never_the_job_branch() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    let brain = dir.path().join(".pitcrew/brain");
    pitcrew_brain::skills::add(
        &brain,
        "my-skill",
        "---\nname: my-skill\ndescription: Project skill\n---\nFollow these steps.\n",
    )
    .unwrap();

    jobs.create_card(&card("SK-1", CHECK)).unwrap();
    let id = jobs.delegate("SK-1", "codex", None).unwrap().id;
    let job = jobs.wait(id, WAIT).await.unwrap();
    assert_eq!(job.status, JobStatus::Succeeded);

    let wt = job.worktree.as_ref().unwrap();
    assert!(wt.join(".claude/skills/my-skill/SKILL.md").exists());
    assert!(wt.join(".claude/skills/my-skill/.pitcrew-managed").exists());

    let branch = job.branch.as_ref().unwrap();
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["ls-tree", "-r", "--name-only", branch])
        .output()
        .unwrap();
    assert!(out.status.success());
    let tree = String::from_utf8_lossy(&out.stdout);
    assert!(!tree.contains(".claude/skills"), "{tree}");
    assert!(!tree.contains("my-skill"), "{tree}");
}
