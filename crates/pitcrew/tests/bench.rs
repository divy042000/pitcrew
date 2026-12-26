//! The benchmark harness, with a fake worker.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use pitcrew::bench::{Options, run, tasks};
use pitcrew_core::Config;
use pitcrew_runners::{FakeRunner, Runner};

#[tokio::test]
async fn hidden_tests_decide_not_the_visible_check() {
    let dir = tempfile::tempdir().unwrap();
    let task = dir.path().join("tasks/one");
    std::fs::create_dir_all(task.join("repo")).unwrap();
    std::fs::create_dir_all(task.join("hidden")).unwrap();
    std::fs::write(task.join("repo/README.md"), "start\n").unwrap();
    // The check looks for a committed file; the hidden folder is only copied in.
    std::fs::write(
        task.join("task.toml"),
        "title = \"t\"\ngoal = \"g\"\ncheck = \"git cat-file -e HEAD:out.txt\"\n",
    )
    .unwrap();
    let mut worker = FakeRunner::succeeding("agy", "done");
    worker.writes = vec![("out.txt".into(), "hello\n".into())];
    let workers: Vec<Arc<dyn Runner>> = vec![Arc::new(worker)];
    let all = tasks(&dir.path().join("tasks")).unwrap();
    let results = dir.path().join("r.json");
    let options = Options {
        runs: 1,
        ..Options::default()
    };
    let mut out = Vec::new();
    let done = run(
        &Config::default(),
        &all,
        &workers,
        &options,
        &results,
        &mut out,
    )
    .await
    .unwrap();
    assert_eq!(done.len(), 2);
    assert!(done.iter().all(|o| o.passed), "{done:?}");
    assert!(results.is_file());
}

#[test]
fn the_shipped_tasks_load() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/tasks");
    assert_eq!(tasks(&dir).unwrap().len(), 10);
}
