//! Cards go to roles in the org chart, and climb the engineer ladder.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{card, project, writer};
use pitcrew_core::JobStatus;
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

/// A worker that does nothing, so the card's check fails.
fn idle(name: &str) -> FakeRunner {
    FakeRunner::succeeding(name, "did nothing")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_staff_member_gets_the_card() {
    let (_dir, jobs) = project(ORG, vec![writer("agy"), writer("codex")]);
    jobs.create_card(&card("R-1", CHECK)).unwrap();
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
    jobs.create_card(&card("R-2", CHECK)).unwrap();
    jobs.create_card(&card("R-3", CHECK)).unwrap();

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
    jobs.create_card(&card("R-4", CHECK)).unwrap();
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
    jobs.create_card(&card("R-5", CHECK)).unwrap();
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
    jobs.create_card(&card("R-6", CHECK)).unwrap();
    let unknown = jobs.delegate_role("R-6", "cto").unwrap_err();
    assert!(unknown.to_string().contains("no role `cto`"), "{unknown}");
    let principal = jobs.delegate_role("R-6", "svp").unwrap_err();
    assert!(principal.to_string().contains("principal"), "{principal}");
}
