//! The commands people type.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use pitcrew_brain::instructions::replace_block;
use pitcrew_core::calibrate::Overhead;
use pitcrew_core::config::BUILT_IN_CLIS;
use pitcrew_core::ledger::summarize;
use pitcrew_core::trust::trust;
use pitcrew_core::{Autonomy, CardKind, Config, JobStatus, LoadedConfig};
use pitcrew_git::Repo;
use pitcrew_runners::probe::probe_cli;
use pitcrew_runners::{AgyRunner, ClaudeRunner, CodexRunner, ExternalRunner, Runner, SignedIn};
use pitcrew_store::{JobFilter, LogFilter, Record, RunLog, Store, now_ms};
use rmcp::ServiceExt as _;
use ulid::Ulid;

use crate::breaker;
use crate::charter;
use crate::inbox;
use crate::jobs::{Approver, JobManager, PAUSE_FILE};
use crate::mcp::{HubServer, WorkerServer};

/// The config file name, at the top of the repository.
pub const CONFIG_FILE: &str = "pitcrew.toml";

/// Lines `init` makes sure `.gitignore` holds.
const IGNORED: [&str; 8] = [
    ".pitcrew/worktrees/",
    ".pitcrew/logs/",
    ".pitcrew/results/",
    ".pitcrew/paused",
    ".pitcrew/charter.approved",
    ".pitcrew/pitcrew.db*",
    ".pitcrew/dashboard.json",
    ".pitcrew/calibration.json",
];

/// The repository containing `dir` and its configuration.
pub(crate) fn open(dir: &Path) -> Result<(Repo, LoadedConfig)> {
    let repo = Repo::discover(dir)?;
    let path = repo.root().join(CONFIG_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    Ok((repo, Config::from_toml(&text)?))
}

/// Commands to allow by default, chosen from the files at the top of the project.
fn default_commands(root: &Path) -> Vec<&'static str> {
    let kinds: [(&[&str], &[&str]); 4] = [
        (
            &["Cargo.toml"],
            &[
                "cargo test",
                "cargo check",
                "cargo build",
                "cargo clippy",
                "cargo fmt",
            ],
        ),
        (
            &["package.json"],
            &["npm test", "npm run test", "npm run lint", "npm run build"],
        ),
        (
            &["pyproject.toml", "setup.py", "requirements.txt"],
            &["pytest", "python -m pytest"],
        ),
        (&["go.mod"], &["go test", "go vet", "go build"]),
    ];
    kinds
        .iter()
        .filter(|(files, _)| files.iter().any(|f| root.join(f).is_file()))
        .flat_map(|(_, commands)| commands.iter().copied())
        .collect()
}

/// The command that connects a hub to pitcrew.
fn connect_command(hub: &str) -> &'static str {
    match hub {
        "codex" => "codex mcp add pitcrew -- pitcrew mcp",
        "agy" => "agy mcp add pitcrew pitcrew mcp",
        _ => "claude mcp add pitcrew -- pitcrew mcp",
    }
}

/// Sets up pitcrew in a repository. Safe to run again.
pub fn init(dir: &Path, hub: Option<&str>, background: bool, out: &mut impl Write) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let root = repo.root();
    for sub in ["cards", "decisions", "notes"] {
        fs::create_dir_all(root.join(".pitcrew/brain").join(sub))?;
    }
    let config_path = root.join(CONFIG_FILE);
    if !config_path.exists() {
        let hub = hub.unwrap_or("claude");
        let allow = default_commands(root)
            .iter()
            .fold(String::new(), |mut list, c| {
                // Writing to a String can't fail.
                let _ = write!(list, "\n    \"{c}\",");
                list
            });
        let close = if allow.is_empty() { "]" } else { "\n]" };
        let mut text = format!(
            "config_version = 1\nhub = \"{hub}\"\n\n\
             [verify]\n\
             # Commands pitcrew may run to check a worker's change, by how they start.\n\
             # They run without a sandbox. An empty list allows none.\n\
             allow = [{allow}{close}\n"
        );
        if background {
            text.push_str(
                "\n[backlog]\n\
                 # Low-risk work for usage that would otherwise go unused. Add goals and a\n\
                 # daily token budget per CLI (daily_tokens = {{ codex = 200000 }}) to start it.\n\
                 enabled = true\n",
            );
        }
        if pitcrew_runners::probe::find_program("agy", root).is_none()
            && let Some(path) = known_agy_location()
        {
            let _ = write!(
                text,
                "\n[runners.agy]\n# Where Antigravity is installed; it is not on your PATH.\npath = {:?}\n",
                path.to_string_lossy().replace('\\', "/")
            );
        }
        Config::from_toml(&text)?;
        fs::write(&config_path, text)?;
        writeln!(out, "wrote {CONFIG_FILE}")?;
    }
    let config = open(root)?.1.config;
    if background && !config.backlog.enabled {
        writeln!(
            out,
            "note: {CONFIG_FILE} already exists; add `[backlog] enabled = true` to allow background work"
        )?;
    }
    if let Some(wanted) = hub.filter(|h| *h != config.hub) {
        writeln!(
            out,
            "note: {CONFIG_FILE} already says hub = \"{}\"; edit it to use {wanted}",
            config.hub
        )?;
    }

    if config.verify.allow.is_empty() {
        writeln!(
            out,
            "no test commands are allowed yet; add them to [verify] allow"
        )?;
    } else {
        writeln!(
            out,
            "workers' changes may be checked with: {}",
            config.verify.allow.join(", ")
        )?;
    }

    let ignore_path = root.join(".gitignore");
    let mut ignore = fs::read_to_string(&ignore_path).unwrap_or_default();
    let missing: Vec<&str> = IGNORED
        .into_iter()
        .filter(|line| !ignore.lines().any(|l| l.trim() == *line))
        .collect();
    if !missing.is_empty() {
        if !ignore.is_empty() && !ignore.ends_with('\n') {
            ignore.push('\n');
        }
        for line in &missing {
            ignore.push_str(line);
            ignore.push('\n');
        }
        fs::write(&ignore_path, ignore)?;
        writeln!(out, "added pitcrew's working folders to .gitignore")?;
    }
    writeln!(
        out,
        "\nConnect your hub by running this once:\n\n    {}",
        connect_command(&config.hub)
    )?;
    writeln!(out, "\nThen check the setup with: pitcrew doctor")?;
    Ok(())
}

/// Workers with a built-in runner.
const RUNNERS_AVAILABLE: [&str; 3] = ["claude", "codex", "agy"];

/// Workers this build can run: the built-in CLIs that are turned on, and
/// external runners that have a `command` and are turned on. Claude Code is off unless `runners.claude.enabled` is set.
#[must_use]
pub fn runners(config: &Config) -> Vec<Arc<dyn Runner>> {
    let settings = config.runner("agy");
    let agy = (settings.enabled == Some(true)).then(|| {
        let runner = AgyRunner::new("agy", settings.path.clone()).with_env(settings.env.clone());
        Arc::new(runner) as Arc<dyn Runner>
    });
    let others = config
        .runners
        .iter()
        .filter(|(name, settings)| {
            !BUILT_IN_CLIS.contains(&name.as_str()) && settings.enabled == Some(true)
        })
        .filter_map(|(name, settings)| {
            if settings.driver.as_deref() == Some("agy") {
                let runner = AgyRunner::new(name.clone(), settings.path.clone())
                    .with_env(settings.env.clone());
                return Some(Arc::new(runner) as Arc<dyn Runner>);
            }
            let argv = settings.command.clone().filter(|argv| !argv.is_empty())?;
            let runner = ExternalRunner::new(name.clone(), argv).with_env(settings.env.clone());
            Some(Arc::new(runner) as Arc<dyn Runner>)
        })
        .collect::<Vec<_>>();
    let codex = config.runner("codex");
    let codex = (codex.enabled == Some(true)).then(|| {
        let runner = CodexRunner::new("codex", codex.path.clone()).with_env(codex.env.clone());
        Arc::new(runner) as Arc<dyn Runner>
    });
    let claude = config.runner("claude");
    let claude = (claude.enabled == Some(true)).then(|| {
        let runner = ClaudeRunner::new("claude", claude.path.clone()).with_env(claude.env.clone());
        Arc::new(runner) as Arc<dyn Runner>
    });
    agy.into_iter()
        .chain(codex)
        .chain(claude)
        .chain(others)
        .collect()
}

/// A stand-in worker for tests: speaks the line protocol and, with `write`,
/// creates that one file in the folder it is given.
pub fn fake_worker(
    write: Option<&str>,
    who: Option<&str>,
    mut input: impl std::io::BufRead,
    out: &mut impl Write,
) -> Result<()> {
    let mut line = String::new();
    input.read_line(&mut line)?;
    let request: serde_json::Value =
        serde_json::from_str(&line).context("the request line isn't JSON")?;
    if let Some(name) = write {
        let path = Path::new(name);
        if !path.components().all(|c| matches!(c, Component::Normal(_))) {
            bail!("`{name}` must be a path inside the folder");
        }
        let cwd = request["cwd"].as_str().context("the request has no cwd")?;
        fs::write(Path::new(cwd).join(path), "hello\n")?;
    }
    if let Some(var) = who {
        let cwd = request["cwd"].as_str().context("the request has no cwd")?;
        let value = std::env::var(var).unwrap_or_default();
        fs::write(Path::new(cwd).join("who.txt"), format!("{value}\n"))?;
    }
    for event in [
        r#"{"type":"started","data":{"session_id":"ext-1","model":null}}"#,
        r#"{"type":"usage","data":{"input_tokens":10}}"#,
        r#"{"type":"completed","data":{"text":"done"}}"#,
    ] {
        out.write_all(event.as_bytes())?;
        out.write_all(b"\n")?;
    }
    Ok(())
}

/// Checks git, the configuration and each CLI, with a fix for every problem.
pub async fn doctor(dir: &Path, out: &mut impl Write) -> Result<()> {
    let mut problems = 0_u32;
    let config = doctor_config(dir, out, &mut problems)?;
    let measured = Repo::discover(dir)
        .map(|repo| crate::calibrate_cmd::load(repo.root()))
        .unwrap_or_default();
    if config.verify.allow.is_empty() {
        writeln!(
            out,
            "warn  no commands are allowed, so cards with acceptance commands are refused; \
             add them to [verify] allow"
        )?;
    }
    for cli in BUILT_IN_CLIS {
        let settings = config.runner(cli);
        let is_hub = cli == config.hub;
        if !is_hub && settings.enabled != Some(true) {
            writeln!(out, "off   {cli}: not used (turned off)")?;
            continue;
        }
        let role = if is_hub { "hub" } else { "worker" };
        let probe = probe_cli(cli, settings.path.as_deref()).await;
        if !probe.installed {
            if !is_hub && !uses_cli(&config, cli) {
                writeln!(
                    out,
                    "skip  {cli}: not installed, and nothing in your org or routing uses it"
                )?;
                continue;
            }
            writeln!(
                out,
                "FAIL  {cli} ({role}): not found; install it, set runners.{cli}.path, or turn it off"
            )?;
            problems += 1;
            continue;
        }
        let version = probe.version.as_deref().unwrap_or("unknown version");
        if probe.signed_in == SignedIn::No {
            let fix = if cli == "codex" {
                "run `codex login`"
            } else {
                "run `agy` and sign in"
            };
            writeln!(out, "FAIL  {cli} ({role}): {version}, not signed in; {fix}")?;
            problems += 1;
            continue;
        }
        let sign_in = match probe.signed_in {
            SignedIn::Yes => "signed in",
            _ => "sign-in not checked",
        };
        writeln!(out, "ok    {cli} ({role}): {version}, {sign_in}")?;
        if stale_overhead(&measured, cli, probe.version.as_deref()) {
            writeln!(
                out,
                "warn  {cli}: its startup cost was measured on another version; run `pitcrew calibrate overhead --cli {cli}`"
            )?;
        }
        if !is_hub && !RUNNERS_AVAILABLE.contains(&cli) {
            writeln!(
                out,
                "warn  {cli}: this version of pitcrew can't run it as a worker yet"
            )?;
        }
    }
    for (name, settings) in &config.runners {
        if settings.driver.as_deref() == Some("agy") && !BUILT_IN_CLIS.contains(&name.as_str()) {
            problems += check_agy_account(name, settings, out).await?;
            continue;
        }
        let Some(argv) = settings.command.as_ref().filter(|a| !a.is_empty()) else {
            continue;
        };
        if BUILT_IN_CLIS.contains(&name.as_str()) {
            continue;
        }
        if settings.enabled != Some(true) {
            writeln!(out, "off   {name}: external runner, turned off")?;
            continue;
        }
        let runner = ExternalRunner::new(name.clone(), argv.clone()).with_env(settings.env.clone());
        if runner.probe().await.installed {
            writeln!(out, "ok    {name}: external runner, found")?;
        } else {
            writeln!(
                out,
                "FAIL  {name}: external runner not found; check runners.{name}.command"
            )?;
            problems += 1;
        }
    }
    if problems > 0 {
        bail!("{problems} problem(s) found");
    }
    Ok(())
}

/// Whether a startup cost was measured for `cli`, but not on this version.
fn stale_overhead(measured: &[Overhead], cli: &str, version: Option<&str>) -> bool {
    let mut own = measured.iter().filter(|o| o.cli == cli).peekable();
    own.peek().is_some() && own.all(|o| o.version.as_deref() != version)
}

/// Lists jobs.
pub fn status(dir: &Path, out: &mut impl Write) -> Result<()> {
    let db = Repo::discover(dir)?.root().join(".pitcrew/pitcrew.db");
    let jobs = if db.exists() {
        Store::open(&db)?.list(&JobFilter::default())?
    } else {
        Vec::new()
    };
    if jobs.is_empty() {
        writeln!(out, "no jobs yet")?;
        return Ok(());
    }
    writeln!(out, "{:<26}  {:<12}  {:<8}  STATUS", "JOB", "CARD", "CLI")?;
    for job in jobs {
        writeln!(
            out,
            "{:<26}  {:<12}  {:<8}  {}",
            job.id,
            job.card_id,
            job.cli,
            job.status.as_str()
        )?;
    }
    Ok(())
}

/// How each worker has done, from the ledger.
pub fn stats(dir: &Path, out: &mut impl Write) -> Result<()> {
    let db = Repo::discover(dir)?.root().join(".pitcrew/pitcrew.db");
    let (entries, windows) = if db.exists() {
        let store = Store::open(&db)?;
        (store.ledger()?, store.windows()?)
    } else {
        (Vec::new(), Vec::new())
    };
    if entries.is_empty() {
        writeln!(out, "no finished attempts yet")?;
        usage_section(&windows, out)?;
        return Ok(());
    }
    let rows = summarize(&entries);
    let model_width = rows
        .iter()
        .map(|r| r.model.as_deref().unwrap_or("default").len())
        .max()
        .unwrap_or(0)
        .max(16);
    writeln!(
        out,
        "{:<8}  {:<model_width$}  {:<13}  {:>8}  {:>6}  {:>8}  TOKENS/ACCEPTED",
        "CLI", "MODEL", "DIFFICULTY", "ATTEMPTS", "PASSED", "ACCEPTED"
    )?;
    for row in rows {
        let passed = (row.passed * 100)
            .checked_div(row.attempts)
            .map_or_else(|| "-".to_string(), |p| format!("{p}%"));
        writeln!(
            out,
            "{:<8}  {:<model_width$}  {:<13}  {:>8}  {:>6}  {:>8}  {}",
            row.cli,
            row.model.as_deref().unwrap_or("default"),
            row.difficulty.as_deref().unwrap_or("-"),
            row.attempts,
            passed,
            row.accepted,
            row.tokens_per_accepted
                .map_or_else(|| "-".to_string(), |t| t.to_string()),
        )?;
    }
    let week_ago = now_ms().saturating_sub(7 * 86_400 * 1000);
    let recent = entries
        .iter()
        .filter(|e| e.accepted() && e.ended_ms >= week_ago)
        .count();
    writeln!(out, "\ntasks accepted in the last 7 days: {recent}")?;
    usage_section(&windows, out)
}

/// How much of each CLI's window has been used, and what pitcrew has learned
/// about its allowance.
fn usage_section(windows: &[pitcrew_core::quota::Window], out: &mut impl Write) -> Result<()> {
    if windows.is_empty() {
        return Ok(());
    }
    writeln!(out, "\nusage in the current window (weighted tokens)")?;
    let now = now_ms();
    for w in windows {
        let ended = now >= w.ends_ms();
        let used = if ended { 0.0 } else { w.used };
        let allowance = w.allowance().map_or_else(
            || "learning (no limit hit yet)".to_string(),
            |a| format!("about {a:.0} before the limit"),
        );
        let resets = if ended {
            "a new window has started".to_string()
        } else {
            let minutes = w.ends_ms().saturating_sub(now) / 60_000;
            format!("resets in {}h {:02}m", minutes / 60, minutes % 60)
        };
        writeln!(out, "  {:<8}  used {used:.0}; {allowance}; {resets}", w.cli)?;
    }
    Ok(())
}

/// Every job recorded for the project containing `dir`.
fn all_jobs(dir: &Path) -> Result<Vec<pitcrew_core::Job>> {
    let db = Repo::discover(dir)?.root().join(".pitcrew/pitcrew.db");
    if !db.exists() {
        return Ok(Vec::new());
    }
    Ok(Store::open(&db)?.list(&JobFilter::default())?)
}

/// Lists the changes waiting for approval.
pub fn inbox(dir: &Path, out: &mut impl Write) -> Result<()> {
    let jobs = all_jobs(dir)?;
    let waiting = inbox::waiting(&jobs);
    if waiting.is_empty() {
        writeln!(out, "nothing is waiting for you")?;
        return Ok(());
    }
    for job in waiting {
        writeln!(out, "{}  {}  ({})", job.id, job.card_id, job.cli)?;
        if !job.risk_reasons.is_empty() {
            writeln!(out, "    check: {}", job.risk_reasons.join("; "))?;
        }
    }
    writeln!(
        out,
        "\nsee a change: git diff HEAD...pitcrew/<card>-<attempt>"
    )?;
    writeln!(out, "merge one:    pitcrew apply <job>")?;
    Ok(())
}

/// Merges one job's change.
pub async fn apply(dir: &Path, job: &str, out: &mut impl Write) -> Result<()> {
    let id = Ulid::from_string(job).with_context(|| format!("`{job}` is not a job id"))?;
    let (repo, loaded) = open(dir)?;
    JobManager::open(repo, loaded.config, Vec::new())?
        .apply(id, Approver::Founder)
        .await?;
    writeln!(out, "merged")?;
    Ok(())
}

/// What happened in the last `hours`, and what needs a person.
pub fn digest(dir: &Path, hours: u64, out: &mut impl Write) -> Result<()> {
    let now = now_ms();
    let since = now.saturating_sub(hours.saturating_mul(3_600_000));
    let root = Repo::discover(dir)?;
    let paused = breaker::paused(root.root())?;
    if !paused.is_empty() {
        writeln!(
            out,
            "paused after repeated failures: {} (look, then `pitcrew unpause <name>`)",
            paused.join(", ")
        )?;
    }
    write!(out, "{}", inbox::digest(&all_jobs(dir)?, since, now))?;
    Ok(())
}

/// Shows, for each kind of card, its autonomy level and how its merges have gone.
pub fn autonomy(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    let db = repo.root().join(".pitcrew/pitcrew.db");
    let (entries, flagged) = if db.exists() {
        let store = Store::open(&db)?;
        let flagged = store
            .list(&JobFilter::default())?
            .into_iter()
            .filter(|j| j.flagged.is_some())
            .map(|j| j.id)
            .collect();
        (store.ledger()?, flagged)
    } else {
        (Vec::new(), BTreeSet::new())
    };
    let rows = trust(&entries, &flagged);
    writeln!(
        out,
        "{:<9}  {:<5}  {:<6}  {:<6}  NOTE",
        "KIND", "LEVEL", "MERGED", "CLEAN"
    )?;
    for kind in CardKind::ALL {
        let level = loaded.config.charter.autonomy_of(kind);
        let row = rows.iter().find(|r| r.kind == kind);
        let (merged, clean) = row.map_or((0, 0), |r| (r.merged, r.clean));
        let note = match row {
            Some(r) if r.ready && level != Autonomy::L2 => {
                format!(
                    "ready for L2: set `{} = \"L2\"` in [charter.autonomy]",
                    kind.as_str()
                )
            }
            _ => String::new(),
        };
        writeln!(
            out,
            "{:<9}  {:<5}  {merged:<6}  {clean:<6}  {note}",
            kind.as_str(),
            format!("{level:?}")
        )?;
    }
    Ok(())
}

/// Marks a merged change as wrong, which counts against its kind's record.
pub fn flag(dir: &Path, job: &str, reason: &str, out: &mut impl Write) -> Result<()> {
    let id = Ulid::from_string(job).with_context(|| format!("`{job}` is not a job id"))?;
    let (repo, loaded) = open(dir)?;
    let store = Store::open(&repo.root().join(".pitcrew/pitcrew.db"))?;
    let found = store.get(id)?;
    if found.status != JobStatus::Merged {
        bail!(
            "only a merged job can be flagged; this one is {}",
            found.status.as_str()
        );
    }
    store.update(id, |j| j.flagged = Some(reason.to_string()))?;
    writeln!(out, "flagged: {reason}")?;
    let kind = store
        .ledger()?
        .into_iter()
        .find(|e| e.job_id == id)
        .and_then(|e| e.kind);
    if let Some(kind) = kind.filter(|k| loaded.config.charter.autonomy_of(*k) == Autonomy::L2) {
        writeln!(
            out,
            "`{0}` is at L2. Lower it to L1 under [charter.autonomy] in {CONFIG_FILE} \
             (`{0} = \"L1\"`), then run `pitcrew charter approve`.",
            kind.as_str()
        )?;
    }
    Ok(())
}

/// Lets an epic that was paused for failing too often start work again.
pub fn unpause(dir: &Path, epic: &str, out: &mut impl Write) -> Result<()> {
    let repo = Repo::discover(dir)?;
    if breaker::unpause(repo.root(), epic)? {
        writeln!(out, "`{epic}` can start work again")?;
    } else {
        writeln!(out, "`{epic}` wasn't paused")?;
    }
    Ok(())
}

/// Stops new jobs from starting, or lets them start again.
pub fn set_paused(dir: &Path, paused: bool, out: &mut impl Write) -> Result<()> {
    let file = Repo::discover(dir)?.root().join(PAUSE_FILE);
    if paused {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&file, "")?;
        writeln!(out, "paused: no new job will start; running jobs carry on")?;
    } else {
        match fs::remove_file(&file) {
            Ok(()) => writeln!(out, "resumed")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                writeln!(out, "not paused")?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Prints log records as JSON lines.
pub fn logs(
    dir: &Path,
    card: Option<String>,
    job: Option<&str>,
    out: &mut impl Write,
) -> Result<()> {
    let logs = Repo::discover(dir)?.root().join(".pitcrew/logs");
    if !logs.exists() {
        return Ok(());
    }
    let job_id = job
        .map(|j| Ulid::from_string(j).with_context(|| format!("`{j}` is not a job id")))
        .transpose()?;
    let read = RunLog::open(&logs)?.read(&LogFilter {
        job_id,
        card_id: card,
        since_ms: None,
    })?;
    for record in join_message_fragments(read.records) {
        writeln!(out, "{}", serde_json::to_string(&record)?)?;
    }
    if read.skipped > 0 {
        writeln!(
            std::io::stderr(),
            "warning: skipped {} unreadable line(s)",
            read.skipped
        )?;
    }
    Ok(())
}

/// Checks `pitcrew.toml`.
pub fn config_check(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (_, loaded) = open(dir)?;
    for warning in &loaded.warnings {
        writeln!(out, "warning: {warning}")?;
    }
    writeln!(out, "{CONFIG_FILE} is valid")?;
    Ok(())
}

/// Removes finished jobs' worktrees older than `days`.
pub fn gc(dir: &Path, days: u64, out: &mut impl Write) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    let manager = JobManager::open(repo, loaded.config, Vec::new())?;
    let age = Duration::from_secs(days.saturating_mul(86_400));
    let cutoff = now_ms().saturating_sub(u64::try_from(age.as_millis()).unwrap_or(u64::MAX));
    let removed: Vec<PathBuf> = manager.gc(cutoff)?;
    for path in &removed {
        writeln!(out, "removed {}", path.display())?;
    }
    writeln!(out, "{} worktree(s) removed", removed.len())?;
    Ok(())
}

/// Asks whether to allow background work, when pitcrew is set up by hand in a
/// terminal for the first time. Never asks in a script or when set up already.
#[must_use]
pub fn ask_background(dir: &Path) -> bool {
    use std::io::IsTerminal;
    let Ok(repo) = Repo::discover(dir) else {
        return false;
    };
    if repo.root().join(CONFIG_FILE).exists() || !std::io::stdin().is_terminal() {
        return false;
    }
    let mut stdout = std::io::stdout();
    let _ = write!(
        stdout,
        "Enable background work (low-risk tasks when usage would go unused)? [y/N] "
    );
    let _ = stdout.flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The instruction files each CLI reads at the root of a project.
const INSTRUCTION_FILES: [&str; 3] = ["CLAUDE.md", "AGENTS.md", "GEMINI.md"];

/// Writes `.pitcrew/brain/conventions.md` into the pitcrew block of each CLI's
/// instruction file, leaving everything outside the block alone. Files that
/// don't exist are only created with `create`.
pub fn sync_instructions(dir: &Path, create: bool, out: &mut impl Write) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let source = repo.root().join(".pitcrew/brain/conventions.md");
    let conventions = fs::read_to_string(&source)
        .with_context(|| format!("no conventions to share: write {} first", source.display()))?;
    for name in INSTRUCTION_FILES {
        let path = repo.root().join(name);
        let existing = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !create {
                    writeln!(out, "skipped {name}: it doesn't exist (use --create)")?;
                    continue;
                }
                String::new()
            }
            Err(e) => return Err(e).with_context(|| format!("reading {name}")),
        };
        let updated = replace_block(&existing, &conventions).with_context(|| name.to_string())?;
        if updated == existing && path.exists() {
            writeln!(out, "unchanged {name}")?;
        } else {
            fs::write(&path, updated)?;
            writeln!(out, "updated {name}")?;
        }
    }
    Ok(())
}

/// Lists project skills stored in `.pitcrew/brain/skills`.
pub fn skills_list(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (repo, _) = open(dir)?;
    let brain = repo.root().join(".pitcrew/brain");
    let skills = pitcrew_brain::skills::list(&brain);
    if skills.is_empty() {
        writeln!(out, "no skills yet")?;
        return Ok(());
    }
    for skill in skills {
        writeln!(
            out,
            "{}\t{}\t{} chars",
            skill.name,
            skill.description,
            skill.text.chars().count()
        )?;
    }
    Ok(())
}

/// Copies brain skills into configured target folders in the repository root
/// and excludes managed folders from git commits.
fn sync_skills_in_repo(repo: &Repo, config: &Config, out: &mut impl Write) -> Result<()> {
    let brain = repo.root().join(".pitcrew/brain");
    let report = pitcrew_brain::skills::sync(repo.root(), &brain, &config.skills.targets);
    let patterns: Vec<String> = report
        .written
        .iter()
        .map(|p| format!("/{}/", p.trim_matches('/')))
        .collect();
    repo.exclude(&patterns)?;
    for path in &report.written {
        writeln!(out, "written {path}")?;
    }
    for path in &report.removed {
        writeln!(out, "removed {path}")?;
    }
    for path in &report.skipped {
        writeln!(out, "skipped {path}")?;
    }
    Ok(())
}

/// Adds or updates a project skill from `text`, then syncs it to the repo root.
pub fn skills_add_text(dir: &Path, name: &str, text: &str, out: &mut impl Write) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    let brain = repo.root().join(".pitcrew/brain");
    pitcrew_brain::skills::add(&brain, name, text)?;
    writeln!(out, "added skill {name}")?;
    sync_skills_in_repo(&repo, &loaded.config, out)
}

/// Adds or updates a project skill from `file`, then syncs it to the repo root.
pub fn skills_add(dir: &Path, name: &str, file: &Path, out: &mut impl Write) -> Result<()> {
    let text = fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    skills_add_text(dir, name, &text, out)
}

/// Removes a project skill from the brain, then syncs the repo root.
pub fn skills_remove(dir: &Path, name: &str, out: &mut impl Write) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    let brain = repo.root().join(".pitcrew/brain");
    pitcrew_brain::skills::remove(&brain, name)?;
    writeln!(out, "removed skill {name}")?;
    sync_skills_in_repo(&repo, &loaded.config, out)
}

/// Syncs brain skills into the configured target folders at the repo root.
pub fn skills_sync(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    sync_skills_in_repo(&repo, &loaded.config, out)
}

/// Records the charter as it is now as approved, and shows what it allows.
pub fn charter_approve(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    charter::approve(repo.root())?;
    writeln!(out, "charter approved. What agents may do on their own:")?;
    for kind in CardKind::ALL {
        let level = loaded.config.charter.autonomy_of(kind);
        writeln!(out, "  {:<9} {level:?}", kind.as_str())?;
    }
    writeln!(
        out,
        "\nL0 proposals only, L1 work waits for approval, L2 low-risk changes merge by themselves.\n\
         Editing {CONFIG_FILE} or .pitcrew/brain/charter.md cancels this approval."
    )?;
    Ok(())
}

/// Says whether the charter is approved as it stands.
pub fn charter_status(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (repo, _) = open(dir)?;
    if charter::approved(repo.root())? {
        writeln!(out, "approved")?;
    } else {
        writeln!(
            out,
            "not approved: review {CONFIG_FILE}, then run `pitcrew charter approve`"
        )?;
    }
    Ok(())
}

/// Serves the worker tools (brain read, search and notes) on standard input and
/// output until the worker leaves.
pub async fn mcp_worker(dir: &Path) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let service = WorkerServer::new(repo.root().to_path_buf())
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await?;
    service.waiting().await?;
    Ok(())
}

/// Serves the hub tools on standard input and output until the hub leaves.
pub async fn mcp(dir: &Path) -> Result<()> {
    let (repo, loaded) = open(dir)?;
    for warning in &loaded.warnings {
        // Standard output carries the protocol, so messages go to stderr.
        writeln!(std::io::stderr(), "warning: {warning}")?;
    }
    let workers = runners(&loaded.config);
    let jobs = JobManager::open(repo, loaded.config, workers)?;
    jobs.start_scheduler();
    let resumed = jobs.resume_paused()?;
    if resumed > 0 {
        writeln!(std::io::stderr(), "resuming {resumed} paused job(s)")?;
    }
    let service = HubServer::new(jobs)
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await?;
    service.waiting().await?;
    Ok(())
}

/// Takes a merged change back out of your branch with a new commit.
pub fn undo(dir: &Path, job: &str, out: &mut impl Write) -> Result<()> {
    let id = Ulid::from_string(job).with_context(|| format!("`{job}` is not a job id"))?;
    let (repo, loaded) = open(dir)?;
    let commit = JobManager::open(repo, loaded.config, Vec::new())?.undo(id)?;
    writeln!(out, "undone in commit {commit}")?;
    Ok(())
}

/// A stand-in notifier for tests: appends what pitcrew sent it to a file.
pub fn fake_notify(file: &Path) -> Result<()> {
    let get = |name: &str| std::env::var(name).unwrap_or_default();
    let mut text = fs::read_to_string(file).unwrap_or_default();
    let _ = writeln!(
        text,
        "{} | {} | {}",
        get("PITCREW_EVENT"),
        get("PITCREW_CARD"),
        get("PITCREW_MESSAGE")
    );
    fs::write(file, text)?;
    Ok(())
}

/// Checks one Antigravity account runner. Returns how many problems it found.
async fn check_agy_account(
    name: &str,
    settings: &pitcrew_core::config::RunnerConfig,
    out: &mut impl Write,
) -> Result<u32> {
    if settings.enabled != Some(true) {
        writeln!(out, "off   {name}: Antigravity account, turned off")?;
        return Ok(0);
    }
    let runner =
        AgyRunner::new(name.to_string(), settings.path.clone()).with_env(settings.env.clone());
    let probe = runner.probe().await;
    if !probe.installed {
        writeln!(
            out,
            "FAIL  {name}: agy not found; set runners.{name}.path to agy's full path"
        )?;
        return Ok(1);
    }
    let version = probe.version.unwrap_or_default();
    match probe.signed_in {
        SignedIn::No => {
            writeln!(
                out,
                "FAIL  {name}: agy {version}, not signed in; run `agy login` for this account"
            )?;
            return Ok(1);
        }
        SignedIn::Yes => writeln!(
            out,
            "ok    {name}: Antigravity account, agy {version}, signed in"
        )?,
        SignedIn::Unknown => writeln!(
            out,
            "ok    {name}: Antigravity account, agy {version}, sign-in not checked"
        )?,
    }
    Ok(0)
}

/// Whether the organisation, the routing or an explicit setting names `cli`.
fn uses_cli(config: &Config, cli: &str) -> bool {
    let staffed = config
        .org
        .values()
        .flat_map(|role| role.staff.iter())
        .any(|entry| entry.split(':').next() == Some(cli));
    let routed = config
        .routing
        .difficulty
        .values()
        .any(|list| list.picks().iter().any(|pick| pick.cli() == cli));
    let asked = config
        .runners
        .get(cli)
        .is_some_and(|r| r.enabled == Some(true));
    staffed || routed || asked
}

/// Where Antigravity installs itself on Windows, if it is there. pitcrew has not
/// seen where it goes on other systems, so it looks nowhere else.
pub(crate) fn known_agy_location() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let path = PathBuf::from(base).join("agy").join("bin").join("agy.exe");
    path.is_file().then_some(path)
}

/// The first lines of `doctor`: the repository and the configuration.
fn doctor_config(dir: &Path, out: &mut impl Write, problems: &mut u32) -> Result<Config> {
    Ok(match open(dir) {
        Ok((repo, loaded)) => {
            writeln!(out, "ok    repository: {}", repo.root().display())?;
            writeln!(out, "ok    {CONFIG_FILE}: valid")?;
            for warning in &loaded.warnings {
                writeln!(out, "warn  {CONFIG_FILE}: {warning}")?;
            }
            loaded.config
        }
        Err(e) => {
            writeln!(out, "FAIL  {e:#}")?;
            *problems += 1;
            Config::default()
        }
    })
}

/// A worker that streams its answer is logged one fragment at a time, which makes the
/// log hard to read. Joins each run of `message` events from one job into one record.
fn join_message_fragments(records: Vec<Record>) -> Vec<Record> {
    let is_message = |r: &Record| r.kind == "event" && r.data["type"] == "message";
    let mut joined: Vec<Record> = Vec::with_capacity(records.len());
    for record in records {
        if is_message(&record)
            && let Some(last) = joined.last_mut()
            && is_message(last)
            && last.job_id == record.job_id
            && let Some(more) = record.data["data"]["text"].as_str()
        {
            let text = format!("{}{more}", last.data["data"]["text"].as_str().unwrap_or(""));
            last.data["data"]["text"] = serde_json::Value::String(text);
            continue;
        }
        joined.push(record);
    }
    joined
}

/// Opens `url` in the default browser. Best effort: the URL is printed as well, so a
/// machine with no browser, or an unusual setup, loses nothing.
pub fn open_in_browser(url: &str) {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        // The empty string is the window title `start` expects before a quoted argument.
        c.args(["/C", "start", ""]);
        c
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fragment(job: Ulid, kind: &str, text: &str) -> Record {
        let mut r = Record::new("event", json!({"type": kind, "data": {"text": text}}));
        r.job_id = Some(job);
        r
    }

    #[test]
    fn streamed_fragments_of_one_message_become_one_record() {
        let (a, b) = (Ulid::from_parts(1, 1), Ulid::from_parts(2, 2));
        let joined = join_message_fragments(vec![
            fragment(a, "message", "Created al"),
            fragment(a, "message", "pha.js"),
            fragment(a, "completed", "done"),
            fragment(b, "message", "other"),
            fragment(b, "message", " job"),
        ]);
        let texts: Vec<_> = joined
            .iter()
            .map(|r| r.data["data"]["text"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(texts, ["Created alpha.js", "done", "other job"]);
    }
}
