//! `pitcrew demo`: one real card on a worker, with the dashboard open to watch it.
//!
//! It makes a small throwaway project, hands one card to Antigravity, and leaves the
//! change waiting for you to merge from the dashboard. It needs no hub and no setup.

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use pitcrew_core::{Acceptance, CardKind, Difficulty, Job, JobStatus, Risk, TaskCard};
use pitcrew_runners::Runner;

use crate::commands;
use crate::dashboard::Dashboard;
use crate::jobs::JobManager;

/// The card id used in the demo project.
const CARD: &str = "DEMO-1";

/// How long the demo waits for the worker before it stops waiting (not stops the job).
const WAIT: Duration = Duration::from_secs(15 * 60);

/// What the demo should do.
#[derive(Debug, Clone, Default)]
pub struct DemoOptions {
    /// A model id for the worker; its own default when `None`.
    pub model: Option<String>,
    /// Open the dashboard in the browser.
    pub open_browser: bool,
    /// Keep the dashboard running after the job ends, until Ctrl-C.
    pub keep_open: bool,
}

/// Makes the demo project in `dir`: a git repository with one commit, a
/// `pitcrew.toml` that allows exactly the demo's own check, and the brain folders.
///
/// # Errors
/// Fails if `git` is missing or a file cannot be written.
pub fn prepare(dir: &Path, agy_path: Option<&Path>) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let git = |args: &[&str]| -> Result<()> {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=pitcrew demo",
                "-c",
                "user.email=demo@localhost",
            ])
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("could not run git; pitcrew needs git installed")?;
        if !status.success() {
            bail!("`git {}` failed", args.join(" "));
        }
        Ok(())
    };
    git(&["init", "-q", "-b", "main"])?;
    std::fs::write(
        dir.join("README.md"),
        "# pitcrew demo\n\nA throwaway project. pitcrew gives one task to a worker here.\n",
    )?;
    let mut config = String::from(
        "config_version = 1\nhub = \"claude\"\n\n\
         [verify]\n# The one check the demo card uses.\nallow = [\"git cat-file\"]\n",
    );
    if let Some(path) = agy_path {
        let _ = writeln!(
            config,
            "\n[runners.agy]\npath = {:?}",
            path.to_string_lossy().replace('\\', "/")
        );
    }
    std::fs::write(dir.join("pitcrew.toml"), config)?;
    commands::init(dir, Some("claude"), false, &mut std::io::sink())?;
    git(&["add", "-A"])?;
    git(&["commit", "-q", "-m", "demo project"])?;
    Ok(())
}

/// The card the demo gives to the worker.
fn demo_card() -> TaskCard {
    TaskCard {
        id: CARD.into(),
        title: "Add a greeting file".into(),
        goal: "Create a file named HELLO.txt in the repository root. It must contain one \
               short line that greets the reader and mentions pitcrew. Change nothing else."
            .into(),
        context_refs: vec![],
        files_in_scope: vec!["HELLO.txt".into()],
        acceptance: Acceptance {
            commands: vec!["git cat-file -e HEAD:HELLO.txt".into()],
            criteria: vec!["HELLO.txt is the only file changed".into()],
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

/// Hands the demo card to `worker`, serves the dashboard so it can be watched,
/// and reports how the job went.
///
/// # Errors
/// Fails if the project cannot be opened, the dashboard cannot start, or the job
/// cannot be created. A job that fails is reported, not an error.
pub async fn run(
    dir: &Path,
    worker: &str,
    runners: Vec<Arc<dyn Runner>>,
    options: &DemoOptions,
    out: &mut impl Write,
) -> Result<Job> {
    let (repo, loaded) = commands::open(dir)?;
    let jobs = JobManager::open(repo, loaded.config, runners)?;
    jobs.start_scheduler();

    let dashboard = Dashboard::bind(dir.to_path_buf(), 0).await?;
    let url = dashboard.url().to_string();
    writeln!(out, "dashboard: {url}")?;
    if options.open_browser {
        commands::open_in_browser(&url);
    }
    let server = tokio::spawn(dashboard.serve());

    jobs.create_card(&demo_card())?;
    let job = jobs.delegate(CARD, worker, options.model.clone())?;
    writeln!(
        out,
        "gave card {CARD} to {worker}{}; watch it on the dashboard",
        options
            .model
            .as_deref()
            .map_or(String::new(), |m| format!(" ({m})"))
    )?;

    let started = std::time::Instant::now();
    let finished = loop {
        let now = jobs.wait(job.id, Duration::from_secs(5)).await?;
        if !matches!(now.status, JobStatus::Queued | JobStatus::Running)
            || started.elapsed() >= WAIT
        {
            break now;
        }
        writeln!(out, "  {:?}, {} s", now.status, started.elapsed().as_secs())?;
    };
    report(&jobs, &finished, started.elapsed(), out)?;

    if options.keep_open {
        writeln!(out, "\nThe dashboard stays open. Press Ctrl-C to stop it.")?;
        let _ = tokio::signal::ctrl_c().await;
    }
    server.abort();
    Ok(finished)
}

/// Prints how the job ended and what to do next.
fn report(jobs: &Arc<JobManager>, job: &Job, took: Duration, out: &mut impl Write) -> Result<()> {
    let result = jobs.result(job.id)?;
    writeln!(out, "\njob {:?} after {} s", job.status, took.as_secs())?;
    if let Some((files, added, removed)) = result.diffstat {
        writeln!(out, "change: {files} file(s), +{added} -{removed}")?;
    }
    for check in &result.acceptance {
        let ok = check.exit == Some(0);
        writeln!(
            out,
            "check: {} -> {}",
            check.cmd,
            if ok { "ok" } else { "failed" }
        )?;
    }
    if let Some(risk) = result.risk {
        writeln!(out, "risk: {risk:?}")?;
    }
    if let Some(summary) = result.summary.as_deref().filter(|s| !s.is_empty()) {
        writeln!(out, "worker says: {summary}")?;
    }
    if job.status == JobStatus::Succeeded {
        writeln!(
            out,
            "\nNothing is merged yet. Open the job on the dashboard to read the diff and \
             merge it, or run `pitcrew apply {}` in the demo project.",
            job.id
        )?;
    }
    Ok(())
}

/// A fresh folder for the demo project, under the system temporary folder.
#[must_use]
pub fn demo_dir() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    std::env::temp_dir().join(format!("pitcrew-demo-{stamp}"))
}

/// The whole `pitcrew demo` command: checks Antigravity, makes the project, runs the card.
///
/// # Errors
/// Fails with a plain message if Antigravity is missing or signed out, and with the
/// underlying error if the project or dashboard cannot be set up.
pub async fn command(
    dir: Option<PathBuf>,
    options: &DemoOptions,
    out: &mut impl Write,
) -> Result<()> {
    let known = commands::known_agy_location();
    let Some(agy) = pitcrew_runners::probe::locate("agy", None).or(known.clone()) else {
        bail!(
            "the demo needs Antigravity (`agy`), and it is not installed or not on your PATH. \
             Install it and sign in once, then run `pitcrew demo` again."
        );
    };
    let probe = pitcrew_runners::probe::probe_cli("agy", Some(&agy)).await;
    if probe.signed_in == pitcrew_runners::SignedIn::No {
        bail!(
            "Antigravity is installed but not signed in. Run `agy login` yourself, then try again."
        );
    }
    let dir = dir.unwrap_or_else(demo_dir);
    // Write the path only when `agy` is not on PATH, so the demo's config stays minimal.
    let on_path = pitcrew_runners::probe::locate("agy", None).is_some();
    writeln!(out, "making the demo project in {}", dir.display())?;
    prepare(&dir, (!on_path).then_some(agy.as_path()))?;
    let (_, loaded) = commands::open(&dir)?;
    let workers = commands::runners(&loaded.config);
    let job = run(&dir, "agy", workers, options, out).await?;
    if job.status == JobStatus::Failed {
        bail!("the demo job failed; the summary above says why");
    }
    Ok(())
}
