//! `pitcrew calibrate`, with a fake worker.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use pitcrew::calibrate_cmd::{export, measure, show};
use pitcrew_core::Event;
use pitcrew_runners::FakeRunner;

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
