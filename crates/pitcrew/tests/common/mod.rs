//! A throwaway git project with a manager that uses only fake workers.

// Test helpers: a failure here should stop the test at once.
#![allow(clippy::unwrap_used, dead_code)]

use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use pitcrew::jobs::JobManager;
use pitcrew_core::{Acceptance, CardKind, Config, Difficulty, Event, Risk, TaskCard};
use pitcrew_git::Repo;
use pitcrew_runners::{FakeRunner, Runner};

pub fn project(config: &str, runners: Vec<FakeRunner>) -> (tempfile::TempDir, Arc<JobManager>) {
    project_with(config, |_| {
        runners
            .into_iter()
            .map(|r| Arc::new(r) as Arc<dyn Runner>)
            .collect()
    })
}

/// Like `project`, but the workers are made from the loaded configuration.
pub fn project_with(
    config: &str,
    runners: impl FnOnce(&Config) -> Vec<Arc<dyn Runner>>,
) -> (tempfile::TempDir, Arc<JobManager>) {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.invalid"],
        &["config", "user.name", "Test"],
        &["config", "core.autocrlf", "false"],
        &["config", "commit.gpgsign", "false"],
        &["commit", "-q", "--allow-empty", "-m", "init"],
    ] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(args)
            .status()
            .unwrap();
        assert!(ok.success(), "git {args:?}");
    }
    fs::write(dir.path().join(".gitignore"), ".pitcrew/\n").unwrap();
    // Unless a test sets its own list, allow the git checks the cards use.
    let config = if config.contains("[verify]") {
        config.to_string()
    } else {
        format!("{config}\n[verify]\nallow = [\"git cat-file\"]")
    };
    // The charter is approved against the file on disk.
    fs::write(dir.path().join("pitcrew.toml"), &config).unwrap();
    let config = Config::from_toml(&config).unwrap().config;
    let runners = runners(&config);
    let manager = JobManager::open(Repo::discover(dir.path()).unwrap(), config, runners).unwrap();
    (dir, manager)
}

pub fn card(id: &str, command: &str) -> TaskCard {
    TaskCard {
        id: id.into(),
        title: "Add a file".into(),
        goal: "Create out.txt".into(),
        context_refs: vec![],
        files_in_scope: vec!["out.txt".into()],
        acceptance: Acceptance {
            commands: vec![command.into()],
            criteria: vec![],
        },
        difficulty: Difficulty::Routine,
        risk: Risk::Low,
        depends_on: vec![],
        target: None,
        contracts: vec![],
        do_not_change: vec![],
        kind: CardKind::default(),
        epic: None,
        frozen_tests: vec![],
        backlog_goal: None,
    }
}

pub fn writer(name: &str) -> FakeRunner {
    let mut fake = FakeRunner::succeeding(name, "I created out.txt");
    fake.writes = vec![("out.txt".into(), "hello\n".into())];
    fake
}

pub fn slow(name: &str) -> FakeRunner {
    FakeRunner {
        name: name.into(),
        events: vec![(
            Duration::from_secs(60),
            Event::Completed {
                text: "late".into(),
            },
        )],
        writes: vec![],
        ..FakeRunner::default()
    }
}
