//! The dashboard answers only this computer, with the token.

#![allow(clippy::unwrap_used)]

mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use common::{card, project, writer};
use pitcrew::dashboard::{Dashboard, router, router_with};
use pitcrew_git::Repo;
use tower::ServiceExt as _;

async fn get(dir: &std::path::Path, uri: &str, host: &str) -> (StatusCode, String) {
    let app = router(Repo::discover(dir).unwrap(), "secret".into(), 4000);
    let request = Request::get(uri)
        .header("host", host)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn it_shows_jobs_only_to_a_local_request_with_the_token() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("C-1", "git cat-file -e HEAD:out.txt"))
        .unwrap();
    let id = jobs.delegate("C-1", "codex", None).unwrap().id;
    jobs.wait(id, std::time::Duration::from_secs(30))
        .await
        .unwrap();

    let local = "127.0.0.1:4000";
    for (uri, host) in [
        ("/api/state", local),
        ("/api/state?token=wrong", local),
        ("/", local),
        ("/api/state?token=secret", "evil.example:4000"),
    ] {
        let (status, body) = get(dir.path(), uri, host).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri} {host}");
        assert_eq!(body, "");
    }
    let (status, body) = get(dir.path(), "/api/state?token=secret", local).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("\"card_id\":\"C-1\""), "{body}");
    assert!(body.contains("\"waiting\":true"), "{body}");
    let (status, page) = get(dir.path(), "/?token=secret", local).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("<h1>pitcrew</h1>"));
}

#[tokio::test]
async fn it_listens_on_the_loopback_address_only() {
    let (dir, _jobs) = project("", vec![]);
    let dashboard = Dashboard::bind(dir.path().into(), 0).await.unwrap();
    assert!(dashboard.address().unwrap().ip().is_loopback());
    assert!(dashboard.url().starts_with("http://127.0.0.1:"));
}

async fn post(
    dir: &std::path::Path,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, String) {
    let app = router(Repo::discover(dir).unwrap(), "secret".into(), 4000);
    let mut request = Request::post(uri).header("host", "127.0.0.1:4000");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

const GOOD: [(&str, &str); 2] = [
    ("x-pitcrew-token", "secret"),
    ("content-type", "application/json"),
];

/// A project with one successful job waiting.
async fn waiting() -> (
    tempfile::TempDir,
    std::sync::Arc<pitcrew::jobs::JobManager>,
    String,
) {
    let (dir, jobs) = project("", vec![writer("codex")]);
    jobs.create_card(&card("D-1", "git cat-file -e HEAD:out.txt"))
        .unwrap();
    let id = jobs.delegate("D-1", "codex", None).unwrap().id;
    jobs.wait(id, std::time::Duration::from_secs(30))
        .await
        .unwrap();
    (dir, jobs, id.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_needs_the_header_token_json_and_our_own_origin() {
    let (dir, jobs, id) = waiting().await;
    let body = format!(r#"{{"job_id":"{id}","action":"apply"}}"#);
    let attempts = [
        (
            "token in the query only",
            vec![("content-type", "application/json")],
            StatusCode::FORBIDDEN,
        ),
        (
            "wrong token",
            vec![
                ("x-pitcrew-token", "nope"),
                ("content-type", "application/json"),
            ],
            StatusCode::FORBIDDEN,
        ),
        (
            "another site's origin",
            vec![GOOD[0], GOOD[1], ("origin", "https://evil.example")],
            StatusCode::FORBIDDEN,
        ),
        (
            "a form content type",
            vec![
                GOOD[0],
                ("content-type", "application/x-www-form-urlencoded"),
            ],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            "plain text",
            vec![GOOD[0], ("content-type", "text/plain")],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
    ];
    for (what, headers, expected) in attempts {
        let (status, _) = post(dir.path(), "/api/decide?token=secret", &headers, &body).await;
        assert_eq!(status, expected, "{what}");
    }
    // Nothing was merged by any of them.
    let job = jobs.result(id.parse().unwrap()).unwrap();
    assert_eq!(job.status, pitcrew_core::JobStatus::Succeeded);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_founder_can_merge_a_waiting_change_from_the_page() {
    let (dir, jobs, id) = waiting().await;
    let mut headers = GOOD.to_vec();
    headers.push(("origin", "http://127.0.0.1:4000"));
    let body = format!(r#"{{"job_id":"{id}","action":"apply"}}"#);
    let (status, text) = post(dir.path(), "/api/decide", &headers, &body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(
        jobs.result(id.parse().unwrap()).unwrap().status,
        pitcrew_core::JobStatus::Merged
    );
    // An unknown action or job is refused, not guessed at.
    let (status, _) = post(
        dir.path(),
        "/api/decide",
        &GOOD,
        r#"{"job_id":"x","action":"apply"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejection_keeps_its_reason_for_the_next_attempt() {
    let (dir, jobs, id) = waiting().await;
    let body = format!(r#"{{"job_id":"{id}","action":"reject","reason":"use the other API"}}"#);
    let (status, text) = post(dir.path(), "/api/decide", &GOOD, &body).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let job = jobs.result(id.parse().unwrap()).unwrap();
    assert_eq!(job.status, pitcrew_core::JobStatus::Rejected);
    // Only a waiting change can be rejected.
    let (status, _) = post(dir.path(), "/api/decide", &GOOD, &body).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_can_pause_and_resume() {
    let (dir, _jobs) = project("", vec![]);
    let paused = dir.path().join(".pitcrew/paused");
    let (status, _) = post(dir.path(), "/api/pause", &GOOD, r#"{"paused":true}"#).await;
    assert_eq!(status, StatusCode::OK);
    assert!(paused.exists());
    let (status, _) = post(dir.path(), "/api/pause", &GOOD, r#"{"paused":false}"#).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!paused.exists());
    let (status, _) = post(
        dir.path(),
        "/api/pause",
        &[("content-type", "application/json")],
        r#"{"paused":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!paused.exists());
}

const ORG_FILE: &str = "[org.svp]\nkind = \"principal\"\nstaff = [\"claude:opus\"]\n\n[org.lead]\nkind = \"lead\"\nstaff = [\"codex:mid\"]\n\n[org.sde]\nkind = \"engineer\"\nstaff = [\"codex:old\"]\nreports_to = \"lead\"\n";

#[tokio::test(flavor = "multi_thread")]
async fn the_org_can_be_edited_and_a_bad_edit_changes_nothing() {
    let (dir, _jobs) = project("", vec![]);
    let file = dir.path().join("pitcrew.toml");
    let original = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        format!("# keep this comment\n{}\n{ORG_FILE}", original.trim_start()),
    )
    .unwrap();
    let before = std::fs::read_to_string(&file).unwrap();

    let bad = r#"{"sde":{"kind":"engineer","staff":["nonsense"]}}"#;
    let (status, why) = post(dir.path(), "/api/org", &GOOD, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
    assert_ne!(why, "");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);

    let good = r#"{"svp":{"kind":"principal","staff":["claude:opus"]},"lead":{"kind":"lead","staff":["codex:mid"]},"sde":{"kind":"engineer","staff":["codex:new"],"reports_to":"lead"}}"#;
    let (status, text) = post(dir.path(), "/api/org", &GOOD, good).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(text.contains("charter approval"), "{text}");
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("# keep this comment") && after.contains("codex:new"),
        "{after}"
    );

    let (status, _) = post(
        dir.path(),
        "/api/org",
        &[("content-type", "application/json")],
        good,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_state_lists_cards_with_their_dependencies_and_where_they_stand() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    let mut a = card("M-1", "git cat-file -e HEAD:out.txt");
    a.epic = Some("orders".into());
    let mut b = card("M-2", "git cat-file -e HEAD:out.txt");
    b.epic = Some("orders".into());
    b.depends_on = vec!["M-1".into()];
    jobs.create_card(&a).unwrap();
    jobs.create_card(&b).unwrap();
    let id = jobs.delegate("M-1", "codex", None).unwrap().id;
    jobs.wait(id, std::time::Duration::from_secs(30))
        .await
        .unwrap();

    let (status, body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK);
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    let cards = state["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0]["id"], "M-1");
    assert_eq!(cards[0]["status"], "succeeded");
    assert_eq!(cards[0]["epic"], "orders");
    assert_eq!(cards[1]["depends_on"], serde_json::json!(["M-1"]));
    assert_eq!(cards[1]["status"], "new");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_shows_a_change_as_a_diff_before_and_after_the_merge() {
    let (dir, _jobs, id) = waiting().await;
    let local = "127.0.0.1:4000";
    let (status, body) = get(
        dir.path(),
        &format!("/api/diff?job={id}&token=secret"),
        local,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("+hello") && body.contains("\"truncated\":false"),
        "{body}"
    );
    // The same rules as every other route: the token, and this computer.
    let (status, _) = get(dir.path(), &format!("/api/diff?job={id}"), local).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = get(dir.path(), "/api/diff?token=secret", local).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get(dir.path(), "/api/diff?job=nope&token=secret", local).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let mut headers = GOOD.to_vec();
    headers.push(("origin", "http://127.0.0.1:4000"));
    let merge = format!(r#"{{"job_id":"{id}","action":"apply"}}"#);
    assert_eq!(
        post(dir.path(), "/api/decide", &headers, &merge).await.0,
        StatusCode::OK
    );
    let (status, body) = get(
        dir.path(),
        &format!("/api/diff?job={id}&token=secret"),
        local,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("+hello"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_page_can_undo_a_merge_and_says_so() {
    let (dir, _jobs, id) = waiting().await;
    let mut headers = GOOD.to_vec();
    headers.push(("origin", "http://127.0.0.1:4000"));
    let merge = format!(r#"{{"job_id":"{id}","action":"apply"}}"#);
    post(dir.path(), "/api/decide", &headers, &merge).await;
    let (_, state) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert!(state.contains("\"can_undo\":true"), "{state}");

    let undo = format!(r#"{{"job_id":"{id}","action":"undo"}}"#);
    let (status, text) = post(dir.path(), "/api/decide", &headers, &undo).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(!dir.path().join("out.txt").exists());
    let (_, state) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert!(
        state.contains("\"can_undo\":false") && state.contains("\"undone\":true"),
        "{state}"
    );
    assert!(
        state.contains("\"status\":\"undone\""),
        "the card is open again: {state}"
    );
    // Twice is refused, and the answer says why.
    let (status, text) = post(dir.path(), "/api/decide", &headers, &undo).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(text.contains("already undone"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_state_carries_what_each_cli_has_used() {
    let (dir, _jobs, _id) = waiting().await;
    let (_, state) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    let value: serde_json::Value = serde_json::from_str(&state).unwrap();
    let day = value["usage"]["last_24h"].as_array().unwrap();
    assert_eq!(day[0]["cli"], "codex");
    assert_eq!(day[0]["attempts"], 1);
    assert!(value["usage"]["windows"].is_array());
}

#[tokio::test(flavor = "multi_thread")]
async fn terminals_show_running_slots_and_queued_jobs() {
    let (dir, jobs) = project("", vec![writer("codex")]);
    let mut c1 = card("T-1", "git cat-file -e HEAD:out.txt");
    c1.title = "First task".into();
    let mut c2 = card("T-2", "git cat-file -e HEAD:out.txt");
    c2.title = "Second task".into();
    let mut c3 = card("T-3", "git cat-file -e HEAD:out.txt");
    c3.title = "Third task".into();
    jobs.create_card(&c1).unwrap();
    jobs.create_card(&c2).unwrap();
    jobs.create_card(&c3).unwrap();

    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();

    let mut j1 = pitcrew_core::Job::new("T-1", "codex", 1);
    j1.status = pitcrew_core::JobStatus::Running;
    j1.slot = Some(1);
    j1.started_ms = Some(1_700_000_000_000);
    j1.delegated_by = Some("claude".into());
    store.insert(&j1).unwrap();

    let mut j2 = pitcrew_core::Job::new("T-2", "codex", 1);
    j2.status = pitcrew_core::JobStatus::Running;
    j2.slot = Some(2);
    j2.started_ms = Some(1_700_000_010_000);
    store.insert(&j2).unwrap();

    let j3 = pitcrew_core::Job::new("T-3", "codex", 1);
    store.insert(&j3).unwrap();

    let (status, body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK);
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();

    let terminals = state["terminals"].as_array().unwrap();
    assert_eq!(terminals.len(), 1);
    let codex = &terminals[0];
    assert_eq!(codex["cli"], "codex");
    assert_eq!(codex["max_parallel"], 2);

    let slots = codex["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0]["slot"], 1);
    assert_eq!(slots[0]["job"]["card_id"], "T-1");
    assert_eq!(slots[0]["job"]["title"], "First task");
    assert_eq!(slots[0]["job"]["delegated_by"], "claude");
    assert_eq!(slots[0]["job"]["started_ms"], 1_700_000_000_000_u64);

    assert_eq!(slots[1]["slot"], 2);
    assert_eq!(slots[1]["job"]["card_id"], "T-2");
    assert_eq!(slots[1]["job"]["title"], "Second task");

    let queued = codex["queued"].as_array().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["card_id"], "T-3");
    assert_eq!(queued[0]["title"], "Third task");

    let page = get(dir.path(), "/?token=secret", "127.0.0.1:4000").await.1;
    assert!(page.contains("<h2>Terminals</h2>"));
}

#[tokio::test(flavor = "multi_thread")]
async fn skills_can_be_added_listed_and_deleted_with_guards() {
    let (dir, _jobs) = project("", vec![]);
    let skill_text =
        "---\nname: check-style\ndescription: Check style rules\n---\n# Steps\n1. Run fmt\n";

    // POST without token is refused.
    let (status, _) = post(
        dir.path(),
        "/api/skill",
        &[("content-type", "application/json")],
        &serde_json::json!({"action": "add", "name": "check-style", "text": skill_text})
            .to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Invalid names (path traversal, capitals) are refused.
    for bad_name in ["../x", "BadName"] {
        let (status, why) = post(
            dir.path(),
            "/api/skill",
            &GOOD,
            &serde_json::json!({"action": "add", "name": bad_name, "text": skill_text}).to_string(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_name}: {why}");
        assert_ne!(why, "");
    }

    // Add via POST.
    let (status, body) = post(
        dir.path(),
        "/api/skill",
        &GOOD,
        &serde_json::json!({"action": "add", "name": "check-style", "text": skill_text})
            .to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["done"],
        "add"
    );

    // State lists it and SKILL.md exists in the target folder.
    let (status, state_body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK);
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    let targets = state["skill_targets"].as_array().unwrap();
    assert_ne!(targets.len(), 0);
    let first_target = targets[0].as_str().unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join(first_target).join("check-style/SKILL.md"))
            .unwrap(),
        skill_text
    );
    let skills = state["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0]["name"], "check-style");
    assert_eq!(skills[0]["description"], "Check style rules");
    assert_eq!(skills[0]["text"], skill_text);
    assert_eq!(skills[0]["chars"], skill_text.chars().count());
    assert_eq!(skills[0]["live"], true);

    // Delete via POST removes it from state and target folder.
    let (status, body) = post(
        dir.path(),
        "/api/skill",
        &GOOD,
        &serde_json::json!({"action": "delete", "name": "check-style"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["done"],
        "delete"
    );
    assert!(!dir.path().join(first_target).join("check-style").exists());
    let (_, state_body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["skills"].as_array().unwrap().len(), 0);

    // A user-created skill folder (no .pitcrew-managed marker) is not deleted by delete.
    let user_dir = dir.path().join(first_target).join("user-own");
    std::fs::create_dir_all(&user_dir).unwrap();
    std::fs::write(user_dir.join("SKILL.md"), "user content").unwrap();
    let user_skill_text = "---\nname: user-own\ndescription: Brain copy\n---\nbrain content\n";
    let (status, body) = post(
        dir.path(),
        "/api/skill",
        &GOOD,
        &serde_json::json!({"action": "add", "name": "user-own", "text": user_skill_text})
            .to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Target folder was skipped because it has no marker, so live is false.
    let (_, state_body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["skills"][0]["live"], false);

    let (status, body) = post(
        dir.path(),
        "/api/skill",
        &GOOD,
        &serde_json::json!({"action": "delete", "name": "user-own"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        std::fs::read_to_string(user_dir.join("SKILL.md")).unwrap(),
        "user content"
    );

    let page = get(dir.path(), "/?token=secret", "127.0.0.1:4000").await.1;
    assert!(page.contains("<h2>Skills</h2>"));
}

#[tokio::test(flavor = "multi_thread")]
async fn state_includes_summary_counts_and_richer_job_fields() {
    let mut worker = pitcrew_runners::FakeRunner::succeeding("codex", "Line one\nLine two");
    worker.writes = vec![("out.txt".into(), "hello\nworld\n".into())];
    let (dir, jobs) = project("", vec![worker]);

    let mut c1 = card("S-1", "git cat-file -e HEAD:out.txt");
    c1.title = "Rich card".into();
    c1.goal = "Write two lines".into();
    jobs.create_card(&c1).unwrap();
    let waiting_id = jobs.delegate("S-1", "codex", None).unwrap().id;
    jobs.wait(waiting_id, std::time::Duration::from_secs(30))
        .await
        .unwrap();

    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();
    let now = pitcrew_store::now_ms();

    let mut running = pitcrew_core::Job::new("MISSING-CARD", "codex", 1);
    running.status = pitcrew_core::JobStatus::Running;
    running.resume_at_ms = Some(now + 60_000);
    store.insert(&running).unwrap();

    let mut paused = pitcrew_core::Job::new("S-1", "codex", 2);
    paused.status = pitcrew_core::JobStatus::Paused;
    paused.resume_at_ms = Some(now + 120_000);
    store.insert(&paused).unwrap();

    let mut failed = pitcrew_core::Job::new("S-1", "codex", 3);
    failed.status = pitcrew_core::JobStatus::Failed;
    failed.ended_ms = Some(now - 5_000);
    store.insert(&failed).unwrap();

    let mut merged_recent = pitcrew_core::Job::new("S-1", "codex", 4);
    merged_recent.status = pitcrew_core::JobStatus::Merged;
    merged_recent.ended_ms = Some(now - 1_000);
    store.insert(&merged_recent).unwrap();

    let mut merged_old = pitcrew_core::Job::new("S-1", "codex", 5);
    merged_old.status = pitcrew_core::JobStatus::Merged;
    merged_old.ended_ms = Some(now.saturating_sub(25 * 3_600_000));
    store.insert(&merged_old).unwrap();

    let (status, body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();

    let expected_slots: u64 = state["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["max_parallel"].as_u64().unwrap())
        .sum();
    let summary = &state["summary"];
    assert_eq!(summary["waiting"], 1);
    assert_eq!(summary["running"], 1);
    assert_eq!(summary["slots_total"], expected_slots);
    assert_eq!(summary["failed"], 0);
    assert_eq!(summary["paused"], 1);
    assert_eq!(summary["merged_24h"], 1);

    let all_jobs = state["jobs"].as_array().unwrap();
    let find = |id: ulid::Ulid| {
        let s = id.to_string();
        all_jobs.iter().find(|j| j["id"] == s.as_str()).unwrap()
    };

    let w = find(waiting_id);
    assert_eq!(w["waiting"], true);
    assert_eq!(w["title"], "Rich card");
    assert_eq!(w["goal"], "Write two lines");
    assert_eq!(w["note"], "Line one");
    assert_eq!(w["report"], "Line one\nLine two");
    assert!(w["resume_at_ms"].is_null());
    assert!(w["ended_ms"].as_u64().is_some());
    assert_eq!(
        w["checks"],
        serde_json::json!([{"cmd": "git cat-file -e HEAD:out.txt", "exit": 0}])
    );
    assert_eq!(
        w["diffstat"],
        serde_json::json!({"files": 1, "insertions": 2, "deletions": 0})
    );

    let r = find(running.id);
    assert_eq!(r["waiting"], false);
    assert!(r["title"].is_null());
    assert!(r["goal"].is_null());
    assert!(r["resume_at_ms"].is_null());
    assert!(r["ended_ms"].is_null());
    for key in ["checks", "diffstat", "report"] {
        assert!(r.get(key).is_none(), "non-waiting job must omit {key}");
    }

    let p = find(paused.id);
    assert_eq!(p["resume_at_ms"], now + 120_000);
    assert!(p["ended_ms"].is_null());
    for key in ["checks", "diffstat", "report"] {
        assert!(p.get(key).is_none(), "paused job must omit {key}");
    }

    let f = find(failed.id);
    assert_eq!(f["ended_ms"], now - 5_000);
    for key in ["checks", "diffstat", "report"] {
        assert!(f.get(key).is_none(), "failed job must omit {key}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn dashboard_settings_are_served_saved_validated_and_guarded() {
    let (dir, _jobs) = project("", vec![]);
    let toml_path = dir.path().join("pitcrew.toml");
    let toml_before = std::fs::read_to_string(&toml_path).unwrap();

    // State carries default settings and a null warning when no file exists.
    let (status, body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    let defaults = serde_json::json!({
        "start_view": "now",
        "theme": "system",
        "density": "comfortable",
        "refresh_seconds": 3,
        "history_limit": 50,
        "panels": ["needs_you", "terminals", "activity"],
        "notify_waiting": true,
        "notify_failed": true,
        "notify_paused": false,
    });
    assert_eq!(state["settings"], defaults);
    assert!(state["settings_warning"].is_null());

    let custom = serde_json::json!({
        "start_view": "work",
        "theme": "dark",
        "density": "compact",
        "refresh_seconds": 10,
        "history_limit": 100,
        "panels": ["activity", "needs_you"],
        "notify_waiting": false,
        "notify_failed": true,
        "notify_paused": true,
    });

    // POST without the token is refused with 403 and writes nothing.
    let (status, _) = post(
        dir.path(),
        "/api/settings",
        &[("content-type", "application/json")],
        &custom.to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!dir.path().join(".pitcrew/dashboard.json").exists());

    // Valid POST is saved, replies {"saved": true}, leaves pitcrew.toml untouched,
    // and shows up in the next state.
    let (status, body) = post(dir.path(), "/api/settings", &GOOD, &custom.to_string()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"saved": true})
    );
    assert_eq!(std::fs::read_to_string(&toml_path).unwrap(), toml_before);

    let (status, state_body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{state_body}");
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["settings"], custom);
    assert!(state["settings_warning"].is_null());

    // Invalid POST (refresh_seconds 1) is refused with 400 and keeps previous settings.
    let mut bad = custom.clone();
    bad["refresh_seconds"] = serde_json::json!(1);
    let (status, why) = post(dir.path(), "/api/settings", &GOOD, &bad.to_string()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
    assert!(why.contains("refresh_seconds"), "{why}");

    // Unparseable JSON is refused with 400 and keeps previous settings.
    let (status, why) = post(dir.path(), "/api/settings", &GOOD, "{not json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
    assert_ne!(why, "");

    let (status, state_body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{state_body}");
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["settings"], custom);
    assert!(state["settings_warning"].is_null());
    assert_eq!(std::fs::read_to_string(&toml_path).unwrap(), toml_before);

    // Broken .pitcrew/dashboard.json makes state show defaults and a warning.
    std::fs::write(dir.path().join(".pitcrew/dashboard.json"), "{ broken").unwrap();
    let (status, state_body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{state_body}");
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["settings"], defaults);
    let warning = state["settings_warning"].as_str().unwrap();
    assert!(warning.contains("Ignored"), "{warning}");
}

#[tokio::test(flavor = "multi_thread")]
async fn summary_failed_counts_cards_whose_latest_build_job_failed() {
    let (dir, _jobs) = project("", vec![]);
    let store = pitcrew_store::Store::open(&dir.path().join(".pitcrew/pitcrew.db")).unwrap();

    // A card whose first build job failed and second succeeded gives failed 0.
    let mut first = pitcrew_core::Job::new("F-1", "codex", 1);
    first.status = pitcrew_core::JobStatus::Failed;
    store.insert(&first).unwrap();

    let mut second = pitcrew_core::Job::new("F-1", "codex", 2);
    second.status = pitcrew_core::JobStatus::Succeeded;
    store.insert(&second).unwrap();

    // A newer failed non-build job must not count as a failed card.
    let mut review = pitcrew_core::Job::new("F-1", "codex", 3);
    review.purpose = pitcrew_core::Purpose::Review;
    review.status = pitcrew_core::JobStatus::Failed;
    store.insert(&review).unwrap();

    let (status, body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["summary"]["failed"], 0);

    // A card whose only build job failed gives failed 1.
    let mut only_failed = pitcrew_core::Job::new("F-2", "codex", 1);
    only_failed.status = pitcrew_core::JobStatus::Failed;
    store.insert(&only_failed).unwrap();

    let (status, body) = get(dir.path(), "/api/state?token=secret", "127.0.0.1:4000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["summary"]["failed"], 1);
}

async fn get_with(
    dir: &std::path::Path,
    presets: Option<std::path::PathBuf>,
    uri: &str,
) -> (StatusCode, String) {
    let app = router_with(Repo::discover(dir).unwrap(), "secret".into(), 4000, presets);
    let request = Request::get(uri)
        .header("host", "127.0.0.1:4000")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn post_with(
    dir: &std::path::Path,
    presets: Option<std::path::PathBuf>,
    uri: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, String) {
    let app = router_with(Repo::discover(dir).unwrap(), "secret".into(), 4000, presets);
    let mut request = Request::post(uri).header("host", "127.0.0.1:4000");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn preset_guards_refuse_missing_token_bad_names_and_apply() {
    let (dir, _jobs) = project("", vec![]);
    let toml_path = dir.path().join("pitcrew.toml");
    let toml_before = std::fs::read_to_string(&toml_path).unwrap();
    let presets_parent = tempfile::tempdir().unwrap();
    let presets_dir = presets_parent.path().join("presets");
    std::fs::create_dir(&presets_dir).unwrap();
    let home = Some(presets_dir.clone());

    // POST without the token is refused with 403.
    let (status, _) = post_with(
        dir.path(),
        home.clone(),
        "/api/preset",
        &[("content-type", "application/json")],
        r#"{"action":"save","name":"starter"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!presets_dir.join("starter").exists());

    // A bad name such as ../x is 400 and creates nothing outside the presets folder.
    let (status, why) = post_with(
        dir.path(),
        home.clone(),
        "/api/preset",
        &GOOD,
        r#"{"action":"save","name":"../x"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
    assert_ne!(why, "");
    assert!(!presets_parent.path().join("x").exists());

    // There is no apply action, and pitcrew.toml is never touched.
    let (status, why) = post_with(
        dir.path(),
        home,
        "/api/preset",
        &GOOD,
        r#"{"action":"apply","name":"starter"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
    assert_eq!(std::fs::read_to_string(&toml_path).unwrap(), toml_before);
}

#[tokio::test(flavor = "multi_thread")]
async fn presets_can_be_saved_listed_replaced_and_deleted() {
    let (dir, _jobs) = project("", vec![]);
    let toml_path = dir.path().join("pitcrew.toml");
    let toml_before = std::fs::read_to_string(&toml_path).unwrap();
    let presets_parent = tempfile::tempdir().unwrap();
    let presets_dir = presets_parent.path().join("presets");
    std::fs::create_dir(&presets_dir).unwrap();
    let home = Some(presets_dir);

    // State starts with no presets and presets_available true.
    let (status, body) = get_with(dir.path(), home.clone(), "/api/state?token=secret").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["presets_available"], true);
    assert_eq!(state["presets"], serde_json::json!([]));

    // Valid save reports saved items and what was left out, and appears in the next state.
    let (status, body) = post_with(
        dir.path(),
        home.clone(),
        "/api/preset",
        &GOOD,
        r#"{"action":"save","name":"starter","description":"First preset"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let saved: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(saved["saved"], "starter");
    assert!(
        saved["saved_items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.contains("pitcrew.toml")))
    );
    assert_ne!(saved["left_out"], serde_json::json!([]));
    assert_eq!(std::fs::read_to_string(&toml_path).unwrap(), toml_before);

    let (status, state_body) = get_with(dir.path(), home.clone(), "/api/state?token=secret").await;
    assert_eq!(status, StatusCode::OK, "{state_body}");
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    let presets = state["presets"].as_array().unwrap();
    assert_eq!(presets.len(), 1);
    assert_eq!(presets[0]["name"], "starter");
    assert_eq!(presets[0]["description"], "First preset");

    // Saving the same name again without force is refused.
    let (status, why) = post_with(
        dir.path(),
        home.clone(),
        "/api/preset",
        &GOOD,
        r#"{"action":"save","name":"starter","description":"Updated"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{why}");
    assert!(why.contains("already exists"), "{why}");

    // Saving the same name with force works and updates the preset.
    let (status, body) = post_with(
        dir.path(),
        home.clone(),
        "/api/preset",
        &GOOD,
        r#"{"action":"save","name":"starter","description":"Updated","force":true}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, state_body) = get_with(dir.path(), home.clone(), "/api/state?token=secret").await;
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["presets"][0]["description"], "Updated");

    // Delete removes the preset.
    let (status, body) = post_with(
        dir.path(),
        home.clone(),
        "/api/preset",
        &GOOD,
        r#"{"action":"delete","name":"starter"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"deleted": "starter"})
    );
    let (_, state_body) = get_with(dir.path(), home, "/api/state?token=secret").await;
    let state: serde_json::Value = serde_json::from_str(&state_body).unwrap();
    assert_eq!(state["presets"], serde_json::json!([]));
    assert_eq!(std::fs::read_to_string(&toml_path).unwrap(), toml_before);
}

#[tokio::test(flavor = "multi_thread")]
async fn presets_without_a_folder_are_unavailable_and_refuse_saves() {
    let (dir, _jobs) = project("", vec![]);

    let (status, body) = get_with(dir.path(), None, "/api/state?token=secret").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(state["presets_available"], false);
    assert_eq!(state["presets"], serde_json::json!([]));

    let (status, why) = post_with(
        dir.path(),
        None,
        "/api/preset",
        &GOOD,
        r#"{"action":"save","name":"starter"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{why}");
    assert!(why.contains("PITCREW_HOME"), "{why}");
}
