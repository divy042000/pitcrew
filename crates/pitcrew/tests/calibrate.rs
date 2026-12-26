//! `pitcrew calibrate`, with a fake worker.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use pitcrew::calibrate_cmd::{export, measure, show};
use pitcrew::experiment_cmd;
use pitcrew_core::experiment::{Experiment, Metric};
use pitcrew_core::{ErrorCode, Event, JobStatus};
use pitcrew_runners::{FakeRunner, Probe, RunError, RunHandle, RunRequest, Runner};
use tokio::sync::mpsc;

#[tokio::test]
async fn an_empty_task_is_measured() {
    let worker = FakeRunner::succeeding("agy", "OK");
    let found = measure(Arc::new(worker), Some("m"), 3).await.unwrap();
    assert_eq!(found.cli, "agy");
    assert_eq!(found.model.as_deref(), Some("m"));
    assert_eq!(found.runs, 3);
    assert_eq!(found.meter, None);
}

#[tokio::test]
async fn a_project_with_nothing_measured_says_what_to_run() {
    let (dir, _jobs) = common::project("", Vec::new());
    let mut out = Vec::new();
    show(dir.path(), &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("pitcrew calibrate overhead"), "{text}");
    let mut json = Vec::new();
    export(dir.path(), &mut json).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&json).unwrap();
    assert_eq!(data["startup"], serde_json::json!([]));
}

#[tokio::test]
async fn a_second_card_of_an_epic_continues_the_first_ones_session_only_when_asked() {
    for (config, warm) in [("[brain]\nwarm_sessions = true\n", true), ("", false)] {
        let mut worker = common::writer("codex");
        worker.events.insert(
            0,
            (
                Duration::ZERO,
                Event::Started {
                    session_id: Some("s-1".into()),
                    model: None,
                },
            ),
        );
        let requests = worker.requests.clone();
        let (_dir, jobs) = common::project(config, vec![worker]);
        for id in ["C-1", "C-2"] {
            let mut card = common::card(id, "git cat-file -e HEAD:out.txt");
            card.epic = Some("E-1".into());
            jobs.create_card(&card).unwrap();
            let job = jobs.delegate(id, "codex", None).unwrap();
            let done = jobs.wait(job.id, Duration::from_secs(60)).await.unwrap();
            assert_eq!(done.warm, warm && id == "C-2", "{id}");
        }
        let seen = requests.lock().unwrap();
        assert_eq!(seen[1].resume.as_deref(), warm.then_some("s-1"));
    }
}

#[tokio::test]
async fn an_experiment_labels_cards_and_is_fixed_once_it_has_one() {
    let (dir, jobs) = common::project("", vec![common::writer("codex")]);
    let experiment = Experiment {
        hypothesis: "bundles save tokens".into(),
        metric: Metric::Tokens,
        min_effect: 0.1,
        control_share: 0.5,
        max_pairs: 50,
    };
    let mut out = Vec::new();
    experiment_cmd::new(dir.path(), "bundles", &experiment, &mut out).unwrap();
    jobs.create_card(&common::card("C-1", "git cat-file -e HEAD:out.txt"))
        .unwrap();
    let job = jobs.delegate("C-1", "codex", None).unwrap();
    assert!(job.arm.unwrap().starts_with("bundles:"));
    jobs.wait(job.id, Duration::from_secs(60)).await.unwrap();

    let file = dir.path().join(".pitcrew/experiments/bundles.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("0.1", "0.4")).unwrap();
    let mut out = Vec::new();
    experiment_cmd::status(dir.path(), &mut out).unwrap();
    let said = String::from_utf8(out).unwrap();
    assert!(said.contains("it is ignored"), "{said}");
}

/// A worker that can't continue any session.
struct Forgetful(FakeRunner);

#[async_trait::async_trait]
impl Runner for Forgetful {
    fn name(&self) -> &str {
        self.0.name()
    }
    async fn probe(&self) -> Probe {
        self.0.probe().await
    }
    async fn start(
        &self,
        request: RunRequest,
        events: mpsc::Sender<Event>,
    ) -> Result<RunHandle, RunError> {
        if request.resume.is_none() {
            return self.0.start(request, events).await;
        }
        let mut lost = FakeRunner::succeeding("codex", "");
        let failed = Event::Failed {
            code: ErrorCode::CliError,
            message: "no such session".into(),
        };
        lost.events = vec![(Duration::ZERO, failed)];
        lost.start(request, events).await
    }
}

#[tokio::test]
async fn a_session_that_cannot_be_continued_does_not_fail_the_card() {
    let mut worker = common::writer("codex");
    let started = Event::Started {
        session_id: Some("s-1".into()),
        model: None,
    };
    worker.events.insert(0, (Duration::ZERO, started));
    let requests = worker.requests.clone();
    let config = "[brain]\nwarm_sessions = true\n";
    let (_dir, jobs) = common::project_with(config, |_| vec![Arc::new(Forgetful(worker))]);
    for id in ["C-1", "C-2"] {
        let mut card = common::card(id, "git cat-file -e HEAD:out.txt");
        card.epic = Some("E-1".into());
        jobs.create_card(&card).unwrap();
        let job = jobs.delegate(id, "codex", None).unwrap();
        let done = jobs.wait(job.id, Duration::from_secs(60)).await.unwrap();
        assert_eq!(done.status, JobStatus::Succeeded, "{:?}", done.summary);
        assert!(!done.warm);
    }
    // Both cards reached the worker without a session to continue.
    assert_eq!(requests.lock().unwrap().len(), 2);
}
