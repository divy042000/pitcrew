//! A web page about one project, for this computer only.
//!
//! It listens on the loopback address, and every request must carry the token
//! printed at launch. The page can approve, reject and pause; those requests
//! (POST) must carry the token in a header, be JSON, and come from this page.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse as _, Response};
use axum::routing::{get, post};
use pitcrew_core::ledger::summarize;
use pitcrew_core::{Config, JobStatus};
use pitcrew_git::Repo;
use pitcrew_store::{JobFilter, Store};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use ulid::Ulid;

use crate::dashboard_settings::{self, DashboardSettings};
use crate::inbox;
use crate::jobs::{Approver, JobManager, PAUSE_FILE};
use crate::preset;
use crate::terminal::{self, Terminals};

const PAGE: &str = include_str!("dashboard.html");
const TOKEN_HEADER: &str = "x-pitcrew-token";

struct Project {
    repo: Repo,
    token: String,
    port: u16,
    presets_home: Option<PathBuf>,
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
        Self::bind_with(dir, port, false).await
    }

    /// `bind`, also serving the CLIs' own terminals when `terminals` is true.
    pub async fn bind_with(dir: PathBuf, port: u16, terminals: bool) -> anyhow::Result<Self> {
        let repo = Repo::discover(&dir)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = listener.local_addr()?.port();
        // Two ids carry 160 random bits.
        let token = format!("{}{}", Ulid::generate(), Ulid::generate());
        let url = format!("http://127.0.0.1:{port}/?token={token}");
        Ok(Self {
            listener,
            router: build(repo, token, port, preset::home_dir(), terminals),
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
    router_with(repo, token, port, preset::home_dir())
}

/// The dashboard's routes with an explicit presets folder.
pub fn router_with(repo: Repo, token: String, port: u16, presets_home: Option<PathBuf>) -> Router {
    build(repo, token, port, presets_home, false)
}

fn build(
    repo: Repo,
    token: String,
    port: u16,
    presets_home: Option<PathBuf>,
    terminals: bool,
) -> Router {
    let extra = if terminals {
        let state = Arc::new(Terminals::new(repo.root().to_path_buf(), port));
        Router::new()
            .route("/terminal", get(terminal::page))
            .route("/terminal/ws", get(terminal::socket))
            .with_state(state)
    } else {
        Router::new()
    };
    let project = Arc::new(Project {
        repo,
        token,
        port,
        presets_home,
    });
    Router::new()
        .route("/", get(move || async move { Html(front(terminals)) }))
        .route("/api/state", get(state))
        .route("/api/diff", get(diff))
        .route("/api/decide", post(decide))
        .route("/api/pause", post(pause))
        .route("/api/org", post(org))
        .route("/api/skill", post(skill))
        .route("/api/settings", post(settings))
        .route("/api/preset", post(preset_action))
        .with_state(project.clone())
        .merge(extra)
        .layer(middleware::from_fn_with_state(project, guard))
}

/// The dashboard page, with a link to the terminals when they are served.
fn front(terminals: bool) -> String {
    // The token is already in this page's address.
    let link = if terminals {
        "\n      <a href=\"/terminal\" class=\"tab\" \
         onclick=\"this.href='/terminal'+location.search\">Terminals</a>"
    } else {
        ""
    };
    PAGE.replace("<!--TERMINALS-->", link)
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

/// Why a POST isn't accepted. Run after `guard`, which has checked the host.
fn post_refused(project: &Project, headers: &HeaderMap) -> Option<StatusCode> {
    // The token in a header only: a link or an image tag from another site can't set one.
    let token = headers
        .get(TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == project.token);
    if !token {
        return Some(StatusCode::FORBIDDEN);
    }
    // A page elsewhere that sends this type must first ask permission, and is refused.
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|t| t.trim() == "application/json")
        });
    if !json {
        return Some(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let ours = [
            format!("http://127.0.0.1:{}", project.port),
            format!("http://localhost:{}", project.port),
        ];
        if !ours.iter().any(|o| origin.to_str().is_ok_and(|v| v == o)) {
            return Some(StatusCode::FORBIDDEN);
        }
    }
    None
}

#[derive(serde::Deserialize)]
struct Decision {
    job_id: String,
    action: String,
    #[serde(default)]
    reason: Option<String>,
}

/// Approves (merges) or rejects a waiting change, as the founder.
async fn decide(State(project): State<Arc<Project>>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(refused) = post_refused(&project, &headers) {
        return refused.into_response();
    }
    let Ok(decision) = serde_json::from_slice::<Decision>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            "expected {job_id, action, reason?}",
        )
            .into_response();
    };
    let Ok(id) = Ulid::from_string(&decision.job_id) else {
        return (StatusCode::BAD_REQUEST, "job_id is not a job id").into_response();
    };
    let result = async {
        let (repo, loaded) = crate::commands::open(project.repo.root())?;
        let jobs = JobManager::open(repo, loaded.config, Vec::new())?;
        match decision.action.as_str() {
            "apply" => jobs.apply(id, Approver::Founder).await?,
            "reject" => jobs.reject(id, decision.reason.as_deref().unwrap_or_default())?,
            "undo" => {
                jobs.undo(id)?;
            }
            other => anyhow::bail!("action must be apply, reject or undo, not `{other}`"),
        }
        anyhow::Ok(decision.action.clone())
    }
    .await;
    match result {
        Ok(action) => Json(json!({"done": action})).into_response(),
        Err(e) => (StatusCode::CONFLICT, e.to_string()).into_response(),
    }
}

/// Replaces the `[org]` table of `pitcrew.toml`. That changes the file, so the
/// charter has to be approved again.
async fn org(State(project): State<Arc<Project>>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(refused) = post_refused(&project, &headers) {
        return refused.into_response();
    }
    let Ok(org) = serde_json::from_slice::<
        std::collections::BTreeMap<String, pitcrew_core::org::Role>,
    >(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            "expected {role: {kind, staff, reports_to?, escalate_to?}}",
        )
            .into_response();
    };
    let path = project.repo.root().join(crate::commands::CONFIG_FILE);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    match crate::config_edit::replace_org(&text, &org) {
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
        Ok(edited) => match std::fs::write(&path, edited) {
            Ok(()) => Json(json!({
                "saved": true,
                "note": "Saving changes pitcrew.toml, which cancels the charter approval until you run `pitcrew charter approve`."
            }))
            .into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        },
    }
}

#[derive(serde::Deserialize)]
struct SkillRequest {
    action: String,
    name: String,
    #[serde(default)]
    text: Option<String>,
}

/// Adds or deletes a project skill and syncs managed target folders.
async fn skill(State(project): State<Arc<Project>>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(refused) = post_refused(&project, &headers) {
        return refused.into_response();
    }
    let Ok(req) = serde_json::from_slice::<SkillRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "expected {action, name, text?}").into_response();
    };
    let mut sink = Vec::new();
    match req.action.as_str() {
        "add" => {
            let Some(text) = req.text.as_deref() else {
                return (StatusCode::BAD_REQUEST, "missing text for add").into_response();
            };
            match crate::commands::skills_add_text(project.repo.root(), &req.name, text, &mut sink)
            {
                Ok(()) => Json(json!({"done": "add"})).into_response(),
                Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
            }
        }
        "delete" => {
            match crate::commands::skills_remove(project.repo.root(), &req.name, &mut sink) {
                Ok(()) => Json(json!({"done": "delete"})).into_response(),
                Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
            }
        }
        other => (
            StatusCode::BAD_REQUEST,
            format!("action must be add or delete, not `{other}`"),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct PresetRequest {
    action: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    force: Option<bool>,
}

/// Saves or deletes a reusable preset. Applying a preset rewrites
/// `pitcrew.toml` and stays a terminal command, so there is no apply action.
async fn preset_action(
    State(project): State<Arc<Project>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refused) = post_refused(&project, &headers) {
        return refused.into_response();
    }
    let Ok(req) = serde_json::from_slice::<PresetRequest>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            "expected {action, name, description?, force?}",
        )
            .into_response();
    };
    let require_home = || {
        project.presets_home.as_deref().ok_or((
            StatusCode::CONFLICT,
            "presets folder is not configured; set PITCREW_HOME",
        ))
    };
    match req.action.as_str() {
        "save" => {
            let home = match require_home() {
                Ok(home) => home,
                Err(resp) => return resp.into_response(),
            };
            let description = req.description.as_deref().unwrap_or_default();
            let force = req.force.unwrap_or(false);
            match preset::save(project.repo.root(), home, &req.name, description, force) {
                Ok(report) => Json(json!({
                    "saved": req.name,
                    "saved_items": report.saved,
                    "left_out": report.left_out,
                }))
                .into_response(),
                Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
            }
        }
        "delete" => {
            let home = match require_home() {
                Ok(home) => home,
                Err(resp) => return resp.into_response(),
            };
            match preset::delete(home, &req.name) {
                Ok(()) => Json(json!({"deleted": req.name})).into_response(),
                Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
            }
        }
        other => (
            StatusCode::BAD_REQUEST,
            format!("action must be save or delete, not `{other}`"),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct PauseRequest {
    paused: bool,
}

/// Validates and saves per-developer dashboard settings to `.pitcrew/dashboard.json`.
async fn settings(
    State(project): State<Arc<Project>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(refused) = post_refused(&project, &headers) {
        return refused.into_response();
    }
    let parsed = match serde_json::from_slice::<DashboardSettings>(&body) {
        Ok(parsed) => parsed,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                format!("Invalid dashboard settings: {e}"),
            )
                .into_response();
        }
    };
    if let Err(why) = parsed.validate() {
        return (StatusCode::BAD_REQUEST, why).into_response();
    }
    match dashboard_settings::save(project.repo.root(), &parsed) {
        Ok(()) => Json(json!({"saved": true})).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Stops new jobs from starting, or lets them start again.
async fn pause(State(project): State<Arc<Project>>, headers: HeaderMap, body: Bytes) -> Response {
    if let Some(refused) = post_refused(&project, &headers) {
        return refused.into_response();
    }
    let Ok(request) = serde_json::from_slice::<PauseRequest>(&body) else {
        return (StatusCode::BAD_REQUEST, "expected {paused: true|false}").into_response();
    };
    let mut sink = Vec::new();
    match crate::commands::set_paused(project.repo.root(), request.paused, &mut sink) {
        Ok(()) => Json(json!({"paused": request.paused})).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// The most of a diff the page is sent; a bigger one is cut and says so.
const DIFF_LIMIT: usize = 200_000;

/// One job's change as a unified diff, for the founder to read before deciding.
/// It is read from git only; nothing in it is run.
async fn diff(State(project): State<Arc<Project>>, RawQuery(query): RawQuery) -> Response {
    let query = query.unwrap_or_default();
    let job = query.split('&').find_map(|pair| pair.strip_prefix("job="));
    let Some(id) = job.and_then(|j| Ulid::from_string(j).ok()) else {
        return (StatusCode::BAD_REQUEST, "expected ?job=<job id>").into_response();
    };
    let text = crate::commands::open(project.repo.root())
        .map_err(|e| e.to_string())
        .and_then(|(repo, loaded)| {
            JobManager::open(repo, loaded.config, Vec::new()).map_err(|e| e.to_string())
        })
        .and_then(|jobs| jobs.diff(id, None).map_err(|e| e.to_string()));
    match text {
        Ok(text) => {
            let truncated = text.len() > DIFF_LIMIT;
            let shown: String = text.chars().take(DIFF_LIMIT).collect();
            Json(json!({"diff": shown, "truncated": truncated})).into_response()
        }
        Err(why) => (StatusCode::CONFLICT, why).into_response(),
    }
}

/// Tokens each worker used, and where each usage window stands.
fn usage(
    windows: &[pitcrew_core::quota::Window],
    ledger: &[pitcrew_core::LedgerEntry],
    now: u64,
) -> Value {
    let day_ago = now.saturating_sub(24 * 3_600_000);
    let mut recent: std::collections::BTreeMap<&str, (u64, u64)> =
        std::collections::BTreeMap::new();
    for entry in ledger.iter().filter(|e| e.ended_ms >= day_ago) {
        let slot = recent.entry(entry.cli.as_str()).or_default();
        slot.0 += 1;
        slot.1 += entry.usage.input_tokens.unwrap_or(0) + entry.usage.output_tokens.unwrap_or(0);
    }
    let windows: Vec<Value> = windows
        .iter()
        .map(|w| {
            let ended = now >= w.ends_ms();
            json!({
                "cli": w.cli,
                "used": if ended { 0.0 } else { w.used },
                "allowance": w.allowance(),
                "resets_in_min": if ended { 0 } else { w.ends_ms().saturating_sub(now) / 60_000 },
            })
        })
        .collect();
    let day: Vec<Value> = recent
        .into_iter()
        .map(
            |(cli, (attempts, tokens))| json!({"cli": cli, "attempts": attempts, "tokens": tokens}),
        )
        .collect();
    json!({"windows": windows, "last_24h": day})
}

async fn state(State(project): State<Arc<Project>>) -> Response {
    match read(&project.repo, project.presets_home.as_deref()) {
        Ok(value) => Json(value).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Reads every saved card, sorted by id.
fn load_cards(folder: &std::path::Path) -> Vec<pitcrew_core::TaskCard> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut cards: Vec<pitcrew_core::TaskCard> = entries
        .filter_map(Result::ok)
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    cards.sort_by(|a, b| a.id.cmp(&b.id));
    cards
}

/// Every saved card with where it stands: the status of its latest build job,
/// else `queued` if the scheduler holds it, else `new`.
fn cards(
    loaded: &[pitcrew_core::TaskCard],
    jobs: &[pitcrew_core::Job],
    queued: &[(String, String)],
) -> Vec<Value> {
    loaded
        .iter()
        .map(|c| {
            // Ids sort by creation time, so the last job is the latest.
            let latest = jobs
                .iter()
                .filter(|j| j.card_id == c.id && j.purpose == pitcrew_core::Purpose::Build)
                .max_by_key(|j| j.id);
            let status = latest.map_or_else(
                || {
                    if queued.iter().any(|(id, _)| *id == c.id) {
                        "queued"
                    } else {
                        "new"
                    }
                },
                |j| {
                    if j.undone.is_some() {
                        "undone"
                    } else {
                        JobStatus::as_str(j.status)
                    }
                },
            );
            json!({
                "id": c.id, "title": c.title, "epic": c.epic,
                "depends_on": c.depends_on, "status": status,
            })
        })
        .collect()
}

/// Terminal board: one entry per enabled runner, with its slots and queued jobs.
fn terminals(config: &Config, jobs: &[pitcrew_core::Job], cards: &[Value]) -> Vec<Value> {
    let titles: std::collections::BTreeMap<&str, &str> = cards
        .iter()
        .filter_map(|c| Some((c.get("id")?.as_str()?, c.get("title")?.as_str()?)))
        .collect();

    let mut names: std::collections::BTreeSet<String> = config.runners.keys().cloned().collect();
    for job in jobs {
        names.insert(job.cli.clone());
    }

    names
        .into_iter()
        .filter_map(|cli| {
            let runner = config.runner(&cli);
            if runner.enabled == Some(false) {
                return None;
            }
            let max_parallel = runner.max_parallel;
            let slots: Vec<Value> = (1..=max_parallel)
                .map(|n| {
                    let job = jobs
                        .iter()
                        .find(|j| {
                            j.cli == cli && j.status == JobStatus::Running && j.slot == Some(n)
                        })
                        .map(|j| {
                            let title = titles
                                .get(j.card_id.as_str())
                                .copied()
                                .unwrap_or(&j.card_id);
                            json!({
                                "id": j.id,
                                "card_id": j.card_id,
                                "title": title,
                                "delegated_by": j.delegated_by,
                                "started_ms": j.started_ms,
                            })
                        });
                    json!({ "slot": n, "job": job })
                })
                .collect();

            let mut queued_jobs: Vec<&pitcrew_core::Job> = jobs
                .iter()
                .filter(|j| {
                    j.cli == cli && matches!(j.status, JobStatus::Queued | JobStatus::Paused)
                })
                .collect();
            queued_jobs.sort_by_key(|j| (j.created_ms, j.id));
            let queued: Vec<Value> = queued_jobs
                .into_iter()
                .map(|j| {
                    let title = titles
                        .get(j.card_id.as_str())
                        .copied()
                        .unwrap_or(&j.card_id);
                    json!({
                        "id": j.id,
                        "card_id": j.card_id,
                        "title": title,
                    })
                })
                .collect();

            Some(json!({
                "cli": cli,
                "max_parallel": max_parallel,
                "slots": slots,
                "queued": queued,
            }))
        })
        .collect()
}

/// Acceptance checks, diffstat and full summary for a waiting job.
fn waiting_details(
    manager: Option<&JobManager>,
    job: &pitcrew_core::Job,
) -> (Vec<Value>, Option<Value>, Option<String>) {
    if let Some(res) = manager.and_then(|m| m.result(job.id).ok()) {
        let checks = res
            .acceptance
            .into_iter()
            .map(|c| json!({ "cmd": c.cmd, "exit": c.exit }))
            .collect();
        let diffstat = res.diffstat.map(|(files, insertions, deletions)| {
            json!({
                "files": files,
                "insertions": insertions,
                "deletions": deletions,
            })
        });
        (checks, diffstat, res.summary)
    } else {
        (Vec::new(), None, job.summary.clone())
    }
}

/// Counts shown at the top of the dashboard.
///
/// `failed` counts cards whose latest `Build` job (highest id) has status
/// `Failed`, not every failed attempt ever recorded.
fn summary(raw_jobs: &[pitcrew_core::Job], waiting: usize, terminals: &[Value], now: u64) -> Value {
    let day_ago = now.saturating_sub(24 * 3_600_000);
    let slots_total: u64 = terminals
        .iter()
        .filter_map(|t| t.get("max_parallel").and_then(Value::as_u64))
        .sum();
    let count_status = |status| raw_jobs.iter().filter(|j| j.status == status).count();
    let mut latest_build: std::collections::BTreeMap<&str, &pitcrew_core::Job> =
        std::collections::BTreeMap::new();
    for job in raw_jobs
        .iter()
        .filter(|j| j.purpose == pitcrew_core::Purpose::Build)
    {
        latest_build
            .entry(job.card_id.as_str())
            .and_modify(|current| {
                if job.id > current.id {
                    *current = job;
                }
            })
            .or_insert(job);
    }
    let failed = latest_build
        .values()
        .filter(|j| j.status == JobStatus::Failed)
        .count();
    let merged_24h = raw_jobs
        .iter()
        .filter(|j| j.status == JobStatus::Merged && j.ended_ms.is_some_and(|t| t >= day_ago))
        .count();
    json!({
        "waiting": waiting,
        "running": count_status(JobStatus::Running),
        "slots_total": slots_total,
        "failed": failed,
        "paused": count_status(JobStatus::Paused),
        "merged_24h": merged_24h,
    })
}

/// JSON items for the jobs list, enriching waiting jobs with check/diff/report details.
fn job_items(
    repo: &Repo,
    raw_jobs: &[pitcrew_core::Job],
    loaded_cards: &[pitcrew_core::TaskCard],
    waiting: &[Ulid],
) -> Vec<Value> {
    let card_map: std::collections::BTreeMap<&str, &pitcrew_core::TaskCard> =
        loaded_cards.iter().map(|c| (c.id.as_str(), c)).collect();
    let manager = if waiting.is_empty() {
        None
    } else {
        crate::commands::open(repo.root())
            .and_then(|(repo, loaded)| {
                JobManager::open(repo, loaded.config, Vec::new()).map_err(anyhow::Error::from)
            })
            .ok()
    };
    raw_jobs
        .iter()
        .map(|j| {
            let note = j.summary.as_deref().and_then(|s| s.lines().next());
            let card = card_map.get(j.card_id.as_str()).copied();
            let is_waiting = waiting.contains(&j.id);
            let mut item = json!({
                "id": j.id, "card_id": j.card_id, "cli": j.cli, "attempt": j.attempt,
                "status": JobStatus::as_str(j.status), "risk": j.risk,
                "risk_reasons": j.risk_reasons, "note": note,
                "slot": j.slot, "started_ms": j.started_ms, "delegated_by": j.delegated_by,
                "waiting": is_waiting,
                "can_undo": j.status == JobStatus::Merged
                    && j.merged_commit.is_some()
                    && j.undone.is_none(),
                "undone": j.undone.is_some(),
                "has_diff": j.worktree.is_some() || j.merged_commit.is_some(),
                "title": card.map(|c| c.title.as_str()),
                "goal": card.map(|c| c.goal.as_str()),
                "resume_at_ms": (j.status == JobStatus::Paused)
                    .then_some(j.resume_at_ms)
                    .flatten(),
                "ended_ms": j.ended_ms,
            });
            if is_waiting && let Some(obj) = item.as_object_mut() {
                let (checks, diffstat, report) = waiting_details(manager.as_deref(), j);
                obj.insert("checks".into(), json!(checks));
                obj.insert("diffstat".into(), json!(diffstat));
                obj.insert("report".into(), json!(report));
            }
            item
        })
        .collect()
}

/// Everything the page shows, read fresh.
fn read(repo: &Repo, presets_home: Option<&std::path::Path>) -> anyhow::Result<Value> {
    let home = repo.root().join(".pitcrew");
    let db = home.join("pitcrew.db");
    let (raw_jobs, ledger, queued, windows) = if db.exists() {
        let store = Store::open(&db)?;
        (
            store.list(&JobFilter::default())?,
            store.ledger()?,
            store.queued()?,
            store.windows()?,
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new(), Vec::new())
    };
    let loaded_cards = load_cards(&home.join("brain/cards"));
    let cards = cards(&loaded_cards, &raw_jobs, &queued);
    let waiting: Vec<Ulid> = inbox::waiting(&raw_jobs).iter().map(|j| j.id).collect();
    let jobs = job_items(repo, &raw_jobs, &loaded_cards, &waiting);
    let config = match std::fs::read_to_string(repo.root().join(crate::commands::CONFIG_FILE)) {
        Ok(text) => Config::from_toml(&text)?.config,
        Err(_) => Config::default(),
    };
    let terminals = terminals(&config, &raw_jobs, &cards);
    let now = pitcrew_store::now_ms();
    let summary = summary(&raw_jobs, waiting.len(), &terminals, now);
    let brain = home.join("brain");
    let first_target = config.skills.targets.first();
    let skills: Vec<Value> = pitcrew_brain::skills::list(&brain)
        .into_iter()
        .map(|s| {
            let live = first_target.is_some_and(|target| {
                repo.root()
                    .join(target)
                    .join(&s.name)
                    .join(".pitcrew-managed")
                    .exists()
            });
            json!({
                "name": s.name,
                "description": s.description,
                "text": s.text,
                "chars": s.text.chars().count(),
                "live": live,
            })
        })
        .collect();
    let (settings, settings_warning) = dashboard_settings::load(repo.root());
    let presets = presets_home.map_or_else(Vec::new, preset::list);
    let presets_available = presets_home.is_some();
    Ok(json!({
        "paused": repo.root().join(PAUSE_FILE).exists(),
        "summary": summary,
        "terminals": terminals,
        "jobs": jobs,
        "cards": cards,
        "stats": summarize(&ledger),
        "usage": usage(&windows, &ledger, now),
        "org": config.org,
        "skills": skills,
        "skill_targets": config.skills.targets,
        "settings": settings,
        "settings_warning": settings_warning,
        "presets": presets,
        "presets_available": presets_available,
    }))
}
