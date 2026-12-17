//! Submitted cards start when each is ready.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project, writer};
use pitcrew::jobs::Approver;
use pitcrew_core::JobStatus;
use pitcrew_core::quota::Window;
use pitcrew_runners::FakeRunner;
use pitcrew_store::{JobFilter, Store};

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";

const ORG: &str = r#"
[org.lead]
kind = "lead"
staff = ["codex:mid"]

[org.sde2]
kind = "engineer"
staff = ["codex:big"]
reports_to = "lead"

[org.svp]
kind = "principal"
staff = ["claude:opus"]
"#;

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(ToString::to_string).collect()
}

fn store(dir: &tempfile::TempDir) -> Store {
    Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_waits_until_what_it_depends_on_is_merged() {
    let (_dir, jobs) = project(ORG, vec![writer("codex")]);
    jobs.create_card(&card("A", CHECK)).unwrap();
    let mut b = card("B", CHECK);
    b.depends_on = vec!["A".into()];
    jobs.create_card(&b).unwrap();
    jobs.create_card(&card("C", CHECK)).unwrap();
    jobs.submit(&ids(&["A", "B", "C"]), "lead").unwrap();

    // A and C are ready; B is not.
    assert_eq!(jobs.tick().unwrap(), 2);
    assert_eq!(
        jobs.queued().unwrap(),
        vec![("B".to_string(), "lead".to_string())]
    );
    assert_eq!(jobs.tick().unwrap(), 0);

    let filter = JobFilter {
        card_id: Some("A".into()),
        status: None,
    };
    let a = jobs.list(&filter).unwrap().pop().expect("A was started");
    assert_eq!(
        jobs.wait(a.id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
    // Succeeded is not merged: B still waits.
    assert_eq!(jobs.tick().unwrap(), 0);

    jobs.apply(a.id, Approver::Founder).await.unwrap();
    assert_eq!(jobs.tick().unwrap(), 1);
    assert_eq!(jobs.queued().unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cli_with_no_room_in_its_window_does_not_get_the_card() {
    let (dir, jobs) = project(ORG, vec![writer("codex")]);
    jobs.create_card(&card("W", CHECK)).unwrap();
    jobs.submit(&ids(&["W"]), "lead").unwrap();

    // Learned allowance 100,000, of which 95,000 is used: a 20,000 card won't fit.
    let mut window = Window::new("codex", 5 * 3_600_000, pitcrew_store::now_ms());
    window.limit_samples = vec![100_000.0];
    window.used = 95_000.0;
    store(&dir).put_window(&window).unwrap();
    assert_eq!(jobs.tick().unwrap(), 0);
    assert_eq!(jobs.queued().unwrap().len(), 1);

    // Once the window has rolled over, it starts.
    window.used = 0.0;
    store(&dir).put_window(&window).unwrap();
    assert_eq!(jobs.tick().unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_that_failed_at_every_level_leaves_the_queue_for_the_founder() {
    let (dir, jobs) = project(ORG, vec![FakeRunner::succeeding("codex", "did nothing")]);
    jobs.create_card(&card("F", CHECK)).unwrap();
    for _ in 0..2 {
        let job = jobs.delegate_role("F", "sde2").unwrap();
        assert_eq!(
            jobs.wait(job.id, WAIT).await.unwrap().status,
            JobStatus::Failed
        );
    }
    jobs.submit(&ids(&["F"]), "sde2").unwrap();
    assert_eq!(jobs.tick().unwrap(), 0);
    assert_eq!(jobs.queued().unwrap().len(), 0);
    let log: String = std::fs::read_dir(dir.path().join(".pitcrew/logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    assert!(
        log.contains("unqueued") && log.contains("re-planning"),
        "{log}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn submitting_checks_every_card_and_the_role_first() {
    let (_dir, jobs) = project(ORG, vec![writer("codex")]);
    jobs.create_card(&card("S", CHECK)).unwrap();
    assert!(jobs.submit(&ids(&["S", "missing"]), "lead").is_err());
    assert_eq!(jobs.queued().unwrap().len(), 0, "all or nothing");
    assert!(jobs.submit(&ids(&["S"]), "nobody").is_err());
    assert!(jobs.submit(&ids(&["S"]), "svp").is_err(), "a principal");
    // Submitting twice keeps one entry.
    jobs.submit(&ids(&["S"]), "lead").unwrap();
    jobs.submit(&ids(&["S"]), "lead").unwrap();
    assert_eq!(jobs.queued().unwrap().len(), 1);
}

const BACKLOG: &str = r#"
[org.svp]
kind = "principal"
staff = ["claude:opus"]

[org.lead]
kind = "lead"
staff = ["codex:mid"]

[org.sde2]
kind = "engineer"
staff = ["agy:big"]
reports_to = "lead"

[backlog]
enabled = true
goals = ["raise test coverage"]
quiet_minutes = 0
reset_within_minutes = 600
stale_days = 1
daily_tokens = { codex = 1000000 }
"#;

fn background(id: &str) -> pitcrew_core::TaskCard {
    let mut c = card(id, CHECK);
    c.kind = pitcrew_core::CardKind::Tests;
    c.backlog_goal = Some(0);
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn background_cards_are_refused_unless_allowed_and_fitting() {
    let (_dir, off) = project(ORG, vec![writer("codex")]);
    assert!(off.backlog_add(&background("B-1"), "lead").is_err(), "off");

    let (_dir, jobs) = project(BACKLOG, vec![writer("codex")]);
    let mut feature = background("B-2");
    feature.kind = pitcrew_core::CardKind::Feature;
    assert!(jobs.backlog_add(&feature, "lead").is_err(), "feature work");
    let mut risky = background("B-3");
    risky.risk = pitcrew_core::Risk::High;
    assert!(jobs.backlog_add(&risky, "lead").is_err(), "risk");
    let mut aimless = background("B-4");
    aimless.backlog_goal = None;
    assert!(jobs.backlog_add(&aimless, "lead").is_err(), "no goal");
    aimless.backlog_goal = Some(5);
    assert!(
        jobs.backlog_add(&aimless, "lead").is_err(),
        "goal out of range"
    );
    assert_eq!(jobs.queued().unwrap().len(), 0);
    jobs.backlog_add(&background("B-5"), "lead").unwrap();
    assert_eq!(jobs.queued().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn background_work_starts_only_near_a_reset_and_then_waits_for_the_founder() {
    let (dir, jobs) = project(BACKLOG, vec![writer("codex")]);
    jobs.backlog_add(&background("B-6"), "lead").unwrap();
    // No window known: the end of it isn't known, so nothing starts.
    assert_eq!(jobs.tick().unwrap(), 0);

    let now = pitcrew_store::now_ms();
    store(&dir)
        .put_window(&Window::new("codex", 3_600_000, now))
        .unwrap();
    assert_eq!(jobs.tick().unwrap(), 1);
    let filter = JobFilter {
        card_id: Some("B-6".into()),
        status: None,
    };
    let job = jobs.list(&filter).unwrap().pop().unwrap();
    let done = jobs.wait(job.id, WAIT).await.unwrap();
    assert_eq!(done.status, JobStatus::Succeeded);
    // Nothing merged it: it waits in the inbox.
    assert_eq!(jobs.list(&filter).unwrap()[0].status, JobStatus::Succeeded);

    // Left alone past `stale_days`, it is dropped.
    store(&dir)
        .update(job.id, |j| j.ended_ms = Some(1))
        .unwrap();
    jobs.tick().unwrap();
    assert_eq!(jobs.list(&filter).unwrap()[0].status, JobStatus::Rejected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recently_used_hub_holds_background_work_back() {
    let config = BACKLOG.replace("quiet_minutes = 0", "quiet_minutes = 20");
    let (dir, jobs) = project(&config, vec![writer("codex")]);
    jobs.backlog_add(&background("B-7"), "lead").unwrap();
    store(&dir)
        .put_window(&Window::new("codex", 3_600_000, pitcrew_store::now_ms()))
        .unwrap();
    jobs.hub_called();
    assert_eq!(jobs.tick().unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_epics_share_the_workers_and_none_takes_more_than_its_share() {
    let (_dir, jobs) = project(ORG, vec![common::slow("codex")]);
    let mut all = Vec::new();
    for epic in ["x", "y"] {
        for n in 1..=3 {
            let mut c = card(&format!("{epic}{n}"), CHECK);
            c.epic = Some(epic.to_string());
            jobs.create_card(&c).unwrap();
            all.push(c.id);
        }
    }
    // The three cards of x are submitted first; y must still get its turn.
    jobs.submit(&all, "lead").unwrap();
    assert_eq!(jobs.tick().unwrap(), 4);
    let running = |epic: &str| {
        jobs.list(&JobFilter::default())
            .unwrap()
            .iter()
            .filter(|j| j.card_id.starts_with(epic))
            .count()
    };
    assert_eq!((running("x"), running("y")), (2, 2));
    assert_eq!(jobs.tick().unwrap(), 0, "both epics are at their limit");
    assert_eq!(jobs.queued().unwrap().len(), 2);
}
