//! A read-only web page about one project, for this computer only.
//!
//! It listens on the loopback address, and every request must carry the token
//! printed at launch.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse as _, Response};
use axum::routing::get;
use pitcrew_core::ledger::summarize;
use pitcrew_core::{Config, JobStatus};
use pitcrew_git::Repo;
use pitcrew_store::{JobFilter, Store};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use ulid::Ulid;

use crate::inbox;
use crate::jobs::PAUSE_FILE;

const PAGE: &str = include_str!("dashboard.html");
const TOKEN_HEADER: &str = "x-pitcrew-token";

struct Project {
    repo: Repo,
    token: String,
    port: u16,
}

/// A bound dashboard, ready to serve.
pub struct Dashboard {
    listener: TcpListener,
    router: Router,
    url: String,
}

impl Dashboard {
    /// Binds to `port` on the loopback address; `0` picks a free one.
    pub async fn bind(dir: PathBuf, port: u16) -> anyhow::Result<Self> {
        let repo = Repo::discover(&dir)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = listener.local_addr()?.port();
        // Two ids carry 160 random bits.
        let token = format!("{}{}", Ulid::generate(), Ulid::generate());
        let url = format!("http://127.0.0.1:{port}/?token={token}");
        Ok(Self {
            listener,
            router: router(repo, token, port),
            url,
        })
    }

    /// The address to open, with its token.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The address it listens on.
    pub fn address(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Serves until the process is stopped.
    pub async fn serve(self) -> std::io::Result<()> {
        axum::serve(self.listener, self.router).await
    }
}

/// The dashboard's routes.
pub fn router(repo: Repo, token: String, port: u16) -> Router {
    let project = Arc::new(Project { repo, token, port });
    Router::new()
        .route("/", get(|| async { Html(PAGE) }))
        .route("/api/state", get(state))
        .layer(middleware::from_fn_with_state(project.clone(), guard))
        .with_state(project)
}

/// Whether a request names this computer and carries the token.
fn allowed(project: &Project, request: &Request) -> bool {
    let header_is = |name, wanted: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == wanted)
    };
    // A web page elsewhere can point its own name at 127.0.0.1.
    let host = header_is("host", &format!("127.0.0.1:{}", project.port))
        || header_is("host", &format!("localhost:{}", project.port));
    let query = request.uri().query().unwrap_or_default();
    let token = header_is(TOKEN_HEADER, &project.token)
        || query
            .split('&')
            .any(|pair| pair.strip_prefix("token=") == Some(project.token.as_str()));
    host && token
}

/// Refuses requests for another host name, or without the token.
async fn guard(State(project): State<Arc<Project>>, request: Request, next: Next) -> Response {
    if !allowed(&project, &request) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
             connect-src 'self'; frame-ancestors 'none'",
        ),
    );
    response
}

async fn state(State(project): State<Arc<Project>>) -> Response {
    match read(&project.repo) {
        Ok(value) => Json(value).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Everything the page shows, read fresh.
fn read(repo: &Repo) -> anyhow::Result<Value> {
    let home = repo.root().join(".pitcrew");
    let db = home.join("pitcrew.db");
    let (jobs, ledger) = if db.exists() {
        let store = Store::open(&db)?;
        (store.list(&JobFilter::default())?, store.ledger()?)
    } else {
        (Vec::new(), Vec::new())
    };
    let waiting: Vec<Ulid> = inbox::waiting(&jobs).iter().map(|j| j.id).collect();
    let jobs: Vec<Value> = jobs
        .iter()
        .map(|j| {
            let note = j.summary.as_deref().and_then(|s| s.lines().next());
            json!({
                "id": j.id, "card_id": j.card_id, "cli": j.cli, "attempt": j.attempt,
                "status": JobStatus::as_str(j.status), "risk": j.risk,
                "risk_reasons": j.risk_reasons, "note": note,
                "waiting": waiting.contains(&j.id),
            })
        })
        .collect();
    let config = match std::fs::read_to_string(repo.root().join(crate::commands::CONFIG_FILE)) {
        Ok(text) => Config::from_toml(&text)?.config,
        Err(_) => Config::default(),
    };
    Ok(json!({
        "paused": repo.root().join(PAUSE_FILE).exists(),
        "jobs": jobs,
        "stats": summarize(&ledger),
        "org": config.org,
    }))
}
