//! `pitcrew calibrate`, with a fake worker.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use pitcrew::calibrate_cmd::{export, measure, show};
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
