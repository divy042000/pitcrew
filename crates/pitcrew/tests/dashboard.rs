//! The dashboard answers only this computer, with the token.

#![allow(clippy::unwrap_used)]

mod common;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use common::{card, project, writer};
use pitcrew::dashboard::{Dashboard, router};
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
