//! Cards go to roles in the org chart, and climb the engineer ladder.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project, writer};
use pitcrew_core::{Contract, JobStatus, TaskCard};
use pitcrew_runners::FakeRunner;

const WAIT: Duration = Duration::from_secs(30);
const CHECK: &str = "git cat-file -e HEAD:out.txt";

const ORG: &str = r#"
[org.svp]
kind = "principal"
staff = ["claude:opus"]

[org.lead]
kind = "lead"
staff = ["codex:mid"]

[org.sde1]
kind = "engineer"
staff = ["agy:flash", "codex:small"]
reports_to = "lead"
escalate_to = "sde2"

[org.sde2]
kind = "engineer"
staff = ["codex:big"]
reports_to = "lead"
"#;

/// A card spelled out enough for the lowest level: files, a check and a contract.
fn mechanical(id: &str, command: &str) -> TaskCard {
    let mut c = card(id, command);
    c.contracts = vec![Contract {
        kind: "file".into(),
        name: "out.txt".into(),
        shape: "contains hello".into(),
    }];
    c
}

/// A worker that does nothing, so the card's check fails.
fn idle(name: &str) -> FakeRunner {
    FakeRunner::succeeding(name, "did nothing")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_staff_member_gets_the_card() {
    let (_dir, jobs) = project(ORG, vec![writer("agy"), writer("codex")]);
    jobs.create_card(&mechanical("R-1", CHECK)).unwrap();
    let job = jobs.delegate_role("R-1", "sde1").unwrap();
    assert_eq!(job.cli, "agy");
    assert_eq!(job.model.as_deref(), Some("flash"));
    assert_eq!(job.role.as_deref(), Some("sde1"));
    assert_eq!(
        jobs.wait(job.id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
    // The role is on the job after it ends.
    assert_eq!(jobs.result(job.id).unwrap().status, JobStatus::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn staff_at_a_usage_limit_are_skipped() {
    let mut agy = writer("agy");
    agy.limit_first = Some(Duration::from_secs(300));
    let (_dir, jobs) = project(ORG, vec![agy, writer("codex")]);
    jobs.create_card(&mechanical("R-2", CHECK)).unwrap();
    jobs.create_card(&mechanical("R-3", CHECK)).unwrap();

    let first = jobs.delegate_role("R-2", "sde1").unwrap();
    assert_eq!(first.cli, "agy");
    assert_eq!(
        jobs.wait(first.id, WAIT).await.unwrap().status,
        JobStatus::Paused
    );

    let second = jobs.delegate_role("R-3", "sde1").unwrap();
    assert_eq!(second.cli, "codex");
    assert_eq!(second.model.as_deref(), Some("small"));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_failures_move_the_card_up_a_level() {
    let (_dir, jobs) = project(ORG, vec![idle("agy"), writer("codex")]);
    jobs.create_card(&mechanical("R-4", CHECK)).unwrap();
    for _ in 0..2 {
        let job = jobs.delegate_role("R-4", "sde1").unwrap();
        assert_eq!(job.role.as_deref(), Some("sde1"));
        assert_eq!(
            jobs.wait(job.id, WAIT).await.unwrap().status,
            JobStatus::Failed
        );
    }
    let third = jobs.delegate_role("R-4", "sde1").unwrap();
    assert_eq!(third.role.as_deref(), Some("sde2"));
    assert_eq!(
        (third.cli.as_str(), third.model.as_deref()),
        ("codex", Some("big"))
    );
    assert_eq!(
        jobs.wait(third.id, WAIT).await.unwrap().status,
        JobStatus::Succeeded
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn failing_at_every_level_needs_replanning() {
    let (_dir, jobs) = project(ORG, vec![idle("agy"), idle("codex")]);
    jobs.create_card(&mechanical("R-5", CHECK)).unwrap();
    for _ in 0..4 {
        let job = jobs.delegate_role("R-5", "sde1").unwrap();
        jobs.wait(job.id, WAIT).await.unwrap();
    }
    let error = jobs.delegate_role("R-5", "sde1").unwrap_err();
    assert!(error.to_string().contains("re-planning"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_roles_and_principals_are_refused() {
    let (_dir, jobs) = project(ORG, vec![writer("agy"), writer("codex")]);
    jobs.create_card(&mechanical("R-6", CHECK)).unwrap();
    let unknown = jobs.delegate_role("R-6", "cto").unwrap_err();
    assert!(unknown.to_string().contains("no role `cto`"), "{unknown}");
    let principal = jobs.delegate_role("R-6", "svp").unwrap_err();
    assert!(principal.to_string().contains("principal"), "{principal}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lowest_level_only_takes_fully_specified_cards() {
    let (_dir, jobs) = project(ORG, vec![writer("agy"), writer("codex")]);
    let mut vague = card("S-1", CHECK);
    vague.files_in_scope.clear();
    vague.acceptance.commands = vec![];
    vague.acceptance.criteria = vec!["it works".into()];
    jobs.create_card(&vague).unwrap();
    let error = jobs.delegate_role("S-1", "sde1").unwrap_err();
    let text = error.to_string();
    for missing in [
        "files_in_scope",
        "acceptance commands",
        "contracts or frozen_tests",
    ] {
        assert!(text.contains(missing), "{text}");
    }
    // The higher level has no such rule.
    assert!(jobs.delegate_role("S-1", "sde2").is_ok());

    jobs.create_card(&mechanical("S-2", CHECK)).unwrap();
    assert!(jobs.delegate_role("S-2", "sde1").is_ok());
}

fn past(card: &str, role: &str, attempt: u32, at: u64) -> pitcrew_core::LedgerEntry {
    pitcrew_core::LedgerEntry {
        job_id: ulid::Ulid::generate(),
        card_id: card.into(),
        cli: "agy".into(),
        model: None,
        difficulty: Some(pitcrew_core::Difficulty::Routine),
        risk: Some(pitcrew_core::Risk::Low),
        attempt,
        status: JobStatus::Merged,
        error: None,
        usage: pitcrew_core::Usage::default(),
        checked: true,
        ended_ms: at,
        pauses: 0,
        kind: Some(pitcrew_core::CardKind::Feature),
        role: Some(role.into()),
        purpose: pitcrew_core::Purpose::Build,
        ..pitcrew_core::LedgerEntry::blank("x")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_level_that_keeps_escalating_is_skipped() {
    let (dir, jobs) = project(ORG, vec![writer("agy"), writer("codex")]);
    // History: twenty cards started at sde1, seven of them moved up to sde2.
    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();
    for i in 0..20 {
        store
            .record_attempt(&past(&format!("old{i}"), "sde1", 1, i))
            .unwrap();
        if i < 7 {
            store
                .record_attempt(&past(&format!("old{i}"), "sde2", 2, i))
                .unwrap();
        }
    }
    jobs.create_card(&mechanical("K-1", CHECK)).unwrap();
    let job = jobs.delegate_role("K-1", "sde1").unwrap();
    assert_eq!(job.role.as_deref(), Some("sde2"));
}

fn record(cli: &str, model: &str, passed: bool, n: usize) -> pitcrew_core::LedgerEntry {
    pitcrew_core::LedgerEntry {
        job_id: ulid::Ulid::generate(),
        card_id: format!("old-{cli}-{n}"),
        cli: cli.into(),
        model: Some(model.into()),
        difficulty: Some(pitcrew_core::Difficulty::Routine),
        risk: Some(pitcrew_core::Risk::Low),
        attempt: 1,
        status: if passed {
            JobStatus::Merged
        } else {
            JobStatus::Failed
        },
        error: None,
        usage: pitcrew_core::Usage::default(),
        checked: true,
        ended_ms: 1,
        pauses: 0,
        kind: None,
        role: Some("lead".into()),
        purpose: pitcrew_core::Purpose::Build,
        ..pitcrew_core::LedgerEntry::blank("x")
    }
}

const TEAM: &str = r#"
[org.svp]
kind = "principal"
staff = ["claude:opus"]

[org.lead]
kind = "lead"
staff = ["agy:flash", "codex:small"]

[org.sde]
kind = "engineer"
staff = ["codex:big"]
reports_to = "lead"
"#;

async fn cli_of_twelve(config: &str) -> Vec<String> {
    let (dir, jobs) = project(config, vec![writer("agy"), writer("codex")]);
    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();
    for n in 0..30 {
        // agy always failed here; codex always passed.
        store
            .record_attempt(&record("agy", "flash", false, n))
            .unwrap();
        store
            .record_attempt(&record("codex", "small", true, n))
            .unwrap();
    }
    let mut chosen = Vec::new();
    for n in 0..12 {
        let id = format!("L-{n}");
        jobs.create_card(&card(&id, CHECK)).unwrap();
        let job = jobs.delegate_role(&id, "lead").unwrap();
        chosen.push(job.cli.clone());
        jobs.wait(job.id, WAIT).await.unwrap();
    }
    chosen
}

#[tokio::test(flavor = "multi_thread")]
async fn learned_routing_is_off_unless_asked_for() {
    let chosen = cli_of_twelve(TEAM).await;
    assert!(chosen.iter().all(|c| c == "agy"), "{chosen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn learned_routing_prefers_the_staff_member_that_has_done_better() {
    let config = format!("[routing]\nlearned = true\n{TEAM}");
    let chosen = cli_of_twelve(&config).await;
    let codex = chosen.iter().filter(|c| *c == "codex").count();
    assert!(codex >= 10, "{chosen:?}");
}
