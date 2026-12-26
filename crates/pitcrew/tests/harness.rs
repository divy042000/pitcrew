//! `pitcrew run` after the plan: handing out, failing over, reviewing, merging.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use pitcrew::harness::{Options, Report, settings, work};
use pitcrew_core::{Config, ErrorCode, Event, JobStatus, TaskCard};
use pitcrew_runners::FakeRunner;
use pitcrew_store::JobFilter;

const YES: &str = r#"{"approve": true, "reasons": ["fine"]}"#;
const NO: &str = r#"{"approve": false, "reasons": ["wrong"]}"#;

/// Writes one file of its own, and answers `verdict` when asked to review.
fn worker(name: &str, verdict: &str) -> FakeRunner {
    let mut fake = FakeRunner::succeeding(name, verdict);
    fake.writes = vec![(format!("{name}.txt").into(), "hello\n".into())];
    fake
}

fn failing(name: &str, code: ErrorCode) -> FakeRunner {
    let mut fake = FakeRunner::succeeding(name, "");
    let message = "no luck".to_string();
    fake.events = vec![(Duration::ZERO, Event::Failed { code, message })];
    fake
}

fn card(id: &str, after: &[&str]) -> TaskCard {
    let mut card = common::card(id, "");
    card.acceptance.commands.clear();
    card.acceptance.criteria = vec!["it exists".into()];
    card.files_in_scope = vec![format!("{id}.txt")];
    card.depends_on = after.iter().map(ToString::to_string).collect();
    card
}

struct Ran {
    report: Report,
    said: String,
    /// (card, CLI, status) of each job, in order.
    jobs: Vec<(String, String, JobStatus)>,
}

async fn run(runners: Vec<FakeRunner>, cards: Vec<TaskCard>, options: Options) -> Ran {
    let clis: Vec<String> = runners.iter().map(|r| r.name.clone()).collect();
    let config = settings(&Config::default(), &options);
    let (dir, _) = common::project("", Vec::new());
    let runners = runners
        .into_iter()
        .map(|r| std::sync::Arc::new(r) as std::sync::Arc<dyn pitcrew_runners::Runner>)
        .collect();
    let repo = pitcrew_git::Repo::discover(dir.path()).unwrap();
    let jobs = pitcrew::jobs::JobManager::open(repo, config.clone(), runners).unwrap();
    let mut out = Vec::new();
    let mut never = |_: &pitcrew_core::Job| false;
    let going = work(&jobs, &config, &clis, cards, &options, &mut never, &mut out);
    let report = tokio::time::timeout(Duration::from_secs(50), going)
        .await
        .unwrap()
        .unwrap();
    let mut all = jobs.list(&JobFilter::default()).unwrap();
    all.sort_by_key(|j| j.id);
    Ran {
        report,
        said: String::from_utf8(out).unwrap(),
        jobs: all
            .into_iter()
            .map(|j| (j.card_id, j.cli, j.status))
            .collect(),
    }
}

#[tokio::test]
async fn independent_cards_are_spread_reviewed_by_the_other_vendor_and_merged() {
    let ran = run(
        vec![worker("codex", YES), worker("agy", YES)],
        vec![card("C-1", &[]), card("C-2", &[])],
        Options::default(),
    )
    .await;
    assert_eq!(ran.report.merged, 2, "{}", ran.said);
    let builders: std::collections::BTreeSet<_> = ran
        .jobs
        .iter()
        .filter(|(_, _, s)| *s == JobStatus::Merged)
        .map(|(_, cli, _)| cli.as_str())
        .collect();
    assert_eq!(builders.len(), 2, "{:?}", ran.jobs);
    assert_eq!(ran.said.matches("(reviewed)").count(), 2, "{}", ran.said);
}

#[tokio::test]
async fn a_card_waits_for_the_one_it_depends_on() {
    let ran = run(
        vec![worker("codex", YES), worker("agy", YES)],
        vec![card("C-1", &[]), card("C-2", &["C-1"])],
        Options::default(),
    )
    .await;
    assert_eq!(ran.report.merged, 2, "{}", ran.said);
    let at = |text: &str| ran.said.find(text).unwrap();
    assert!(at("merged  C-1") < at("build   C-2"), "{}", ran.said);
}

#[tokio::test]
async fn a_signed_out_cli_loses_the_card_to_another() {
    // Codex comes first for a hard card.
    let mut hard = card("C-1", &[]);
    hard.difficulty = pitcrew_core::Difficulty::Hard;
    let ran = run(
        vec![
            failing("codex", ErrorCode::AuthRequired),
            worker("agy", YES),
        ],
        vec![hard],
        Options::default(),
    )
    .await;
    assert_eq!(ran.report.merged, 1, "{}", ran.said);
    assert!(
        ran.said.contains("codex is out for this run"),
        "{}",
        ran.said
    );
}

#[tokio::test]
async fn a_cli_at_its_limit_loses_the_card_to_another() {
    let mut limited = worker("codex", YES);
    limited.limit_first = Some(Duration::from_secs(3600));
    let mut hard = card("C-1", &[]);
    hard.difficulty = pitcrew_core::Difficulty::Hard;
    let ran = run(
        vec![limited, worker("agy", YES)],
        vec![hard],
        Options::default(),
    )
    .await;
    assert_eq!(ran.report.merged, 1, "{}", ran.said);
    assert!(ran.said.contains("codex is resting"), "{}", ran.said);
    assert!(
        ran.jobs
            .contains(&("C-1".into(), "codex".into(), JobStatus::Cancelled)),
        "{:?}",
        ran.jobs
    );
}

#[tokio::test]
async fn a_rejected_change_goes_to_another_cli_and_then_gives_up() {
    let ran = run(
        vec![worker("codex", NO), worker("agy", NO)],
        vec![card("C-1", &[]), card("C-2", &["C-1"])],
        Options::default(),
    )
    .await;
    assert_eq!(ran.report.failed, 2, "{}", ran.said);
    let tried: std::collections::BTreeSet<_> = ran
        .jobs
        .iter()
        .filter(|(_, _, s)| *s == JobStatus::Rejected)
        .map(|(_, cli, _)| cli.as_str())
        .collect();
    assert_eq!(tried.len(), 2, "{:?}", ran.jobs);
    assert!(ran.said.contains("C-1 was not merged"), "{}", ran.said);
}

#[tokio::test]
async fn a_card_given_to_a_role_moves_on_from_a_signed_out_cli() {
    let config = "[org.cto]\nkind = \"principal\"\nstaff = [\"claude:big\"]\n\
                  [org.lead]\nkind = \"lead\"\nstaff = [\"codex:big\"]\n\
                  [org.sde]\nkind = \"engineer\"\nstaff = [\"codex:m\", \"agy:m\"]\n\
                  reports_to = \"lead\"\n[verify]\nallow = [\"git cat-file\"]\n";
    let (_dir, jobs) = common::project(
        config,
        vec![
            failing("codex", ErrorCode::AuthRequired),
            common::writer("agy"),
        ],
    );
    let mut card = common::card("C-1", "git cat-file -e HEAD:out.txt");
    card.contracts = vec![pitcrew_core::Contract {
        kind: "file".into(),
        name: "out.txt".into(),
        shape: "text".into(),
    }];
    jobs.create_card(&card).unwrap();
    let first = jobs.delegate_role("C-1", "sde").unwrap();
    assert_eq!(first.cli, "codex");
    let ended = jobs.wait(first.id, Duration::from_secs(30)).await.unwrap();
    assert_eq!(ended.status, JobStatus::Failed);
    assert_eq!(jobs.tick().unwrap(), 1);
    let all = jobs.list(&JobFilter::default()).unwrap();
    assert!(all.iter().any(|j| j.cli == "agy"), "{all:?}");
}
