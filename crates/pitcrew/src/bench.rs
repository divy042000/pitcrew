//! `pitcrew bench`: the same small tasks, with hidden tests, given to each
//! worker with and without pitcrew's context, so claims can be checked.
//!
//! A task is a folder holding `task.toml`, `repo/` (the starting project) and
//! `hidden/` (tests the worker never sees).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use pitcrew_core::{Acceptance, CardKind, Config, Difficulty, JobStatus, Risk, TaskCard, verify};
use pitcrew_git::Repo;
use pitcrew_runners::Runner;
use pitcrew_runners::probe::find_program;
use pitcrew_runners::process::{self, End, Spec};
use pitcrew_store::now_ms;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::commands;
use crate::jobs::JobManager;

/// The two ways a task is run.
pub const ARMS: [&str; 2] = ["solo", "pitcrew"];
/// Longest the hidden tests may run.
const TEST_LIMIT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Deserialize)]
struct TaskFile {
    title: String,
    goal: String,
    check: String,
}

/// One benchmark task.
#[derive(Debug, Clone)]
pub struct Task {
    /// The folder's name.
    pub name: String,
    dir: PathBuf,
    title: String,
    goal: String,
    check: String,
}

/// Reads every task in `dir`, in name order.
pub fn tasks(dir: &Path) -> Result<Vec<Task>> {
    let entries = fs::read_dir(dir).with_context(|| {
        format!(
            "no benchmark tasks at {}; pass --tasks with a folder of them",
            dir.display()
        )
    })?;
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let file = path.join("task.toml");
        if !file.is_file() {
            continue;
        }
        let task: TaskFile = toml::from_str(&fs::read_to_string(&file)?)
            .with_context(|| format!("{} is not a valid task", file.display()))?;
        found.push(Task {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            dir: path,
            title: task.title,
            goal: task.goal,
            check: task.check,
        });
    }
    if found.is_empty() {
        bail!("there are no tasks in {}", dir.display());
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// How one run of one task went.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    /// Task name.
    pub task: String,
    /// `solo` or `pitcrew`.
    pub arm: String,
    /// Worker name.
    pub cli: String,
    /// Model, when one was chosen.
    pub model: Option<String>,
    /// 1 for the first run.
    pub run: u32,
    /// The visible check passed.
    pub checked: bool,
    /// The hidden tests passed too.
    pub passed: bool,
    /// Input and output tokens, if reported.
    pub tokens: Option<u64>,
    /// Seconds taken.
    pub seconds: u64,
    /// Why it failed, if it did.
    pub error: Option<String>,
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let program = find_program("git", dir).context("git was not found")?;
    let done = Command::new(program)
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()?;
    if !done.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&done.stderr)
        );
    }
    Ok(())
}

/// A fresh git project holding the task's starting files.
fn prepare(task: &Task, dir: &Path) -> Result<()> {
    copy_tree(&task.dir.join("repo"), dir)?;
    fs::write(dir.join(".gitignore"), ".pitcrew/\n")?;
    git(dir, &["init", "-q", "-b", "main"])?;
    git(dir, &["config", "user.email", "bench@example.invalid"])?;
    git(dir, &["config", "user.name", "pitcrew bench"])?;
    git(dir, &["config", "commit.gpgsign", "false"])?;
    git(dir, &["config", "core.autocrlf", "false"])?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "start"])
}

/// Runs the hidden tests against the worker's files.
async fn hidden_tests(task: &Task, worktree: &Path, allow: &[String]) -> Result<bool> {
    copy_tree(&task.dir.join("hidden"), worktree)?;
    let mut words = verify::check(&task.check, allow)?.into_iter();
    let name = words.next().unwrap_or_default();
    let program =
        find_program(&name, worktree).with_context(|| format!("`{name}` was not found"))?;
    let spec = Spec {
        program,
        args: words.map(Into::into).collect(),
        cwd: worktree.to_path_buf(),
        stdin: None,
        timeout: TEST_LIMIT,
        keep_env: Vec::new(),
        env: Vec::new(),
    };
    let (_keep, never) = watch::channel(false);
    let done = process::run(spec, never, |_| {}).await?;
    Ok(done.end == End::Exited(Some(0)))
}

/// The settings for one arm: the user's runners, and nothing else of theirs
/// that would change the result.
fn settings(base: &Config, task: &Task, arm: &str) -> Config {
    let mut config = Config {
        // Nobody is the hub in a benchmark, so every CLI may be measured.
        hub: "pitcrew".into(),
        runners: base.runners.clone(),
        ..Config::default()
    };
    config.verify.allow = vec![task.check.clone()];
    config.brain.bundle = arm == "pitcrew";
    config
}

async fn attempt(
    base: &Config,
    task: &Task,
    arm: &str,
    worker: Arc<dyn Runner>,
    model: Option<&str>,
    dir: &Path,
) -> Result<(pitcrew_core::Job, bool)> {
    prepare(task, dir)?;
    let config = settings(base, task, arm);
    let allow = config.verify.allow.clone();
    let cli = worker.name().to_string();
    let limit = 60 * u64::from(config.runner(&cli).timeout_minutes) + 120;
    let jobs = JobManager::open(Repo::discover(dir)?, config, vec![worker])?;
    let card = TaskCard {
        id: "BENCH-1".into(),
        title: task.title.clone(),
        goal: task.goal.clone(),
        context_refs: Vec::new(),
        files_in_scope: Vec::new(),
        acceptance: Acceptance {
            commands: vec![task.check.clone()],
            criteria: Vec::new(),
        },
        difficulty: Difficulty::Routine,
        risk: Risk::Low,
        depends_on: Vec::new(),
        target: None,
        contracts: Vec::new(),
        do_not_change: Vec::new(),
        kind: CardKind::default(),
        epic: None,
        frozen_tests: Vec::new(),
        backlog_goal: None,
    };
    jobs.create_card(&card)?;
    let job = jobs.delegate(&card.id, &cli, model.map(String::from))?;
    let done = jobs.wait(job.id, Duration::from_secs(limit)).await?;
    let passed = match (&done.status, &done.worktree) {
        (JobStatus::Succeeded, Some(worktree)) => hidden_tests(task, worktree, &allow).await?,
        _ => false,
    };
    Ok((done, passed))
}

/// What to run.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Model for every worker; its own default when absent.
    pub model: Option<String>,
    /// Times each task runs in each arm.
    pub runs: u32,
    /// Only these arms; both when empty.
    pub arms: Vec<String>,
}

/// Runs every task with every worker in every arm, keeping `results` up to date
/// after each run so that nothing is lost if it is stopped.
pub async fn run(
    base: &Config,
    tasks: &[Task],
    workers: &[Arc<dyn Runner>],
    options: &Options,
    results: &Path,
    out: &mut impl Write,
) -> Result<Vec<Outcome>> {
    let arms: Vec<&str> = if options.arms.is_empty() {
        ARMS.to_vec()
    } else {
        options.arms.iter().map(String::as_str).collect()
    };
    if let Some(parent) = results.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut all = Vec::new();
    for round in 1..=options.runs.max(1) {
        for task in tasks {
            for worker in workers {
                for arm in &arms {
                    let cli = worker.name().to_string();
                    let dir = std::env::temp_dir().join(format!(
                        "pitcrew-bench-{}-{}",
                        std::process::id(),
                        now_ms()
                    ));
                    let started = std::time::Instant::now();
                    let done = attempt(
                        base,
                        task,
                        arm,
                        Arc::clone(worker),
                        options.model.as_deref(),
                        &dir,
                    )
                    .await;
                    let seconds = started.elapsed().as_secs();
                    // Leftovers in the temporary folder are harmless.
                    let _ = fs::remove_dir_all(&dir);
                    let (checked, passed, tokens, error) = match done {
                        Ok((job, passed)) => {
                            let checked = job.status == JobStatus::Succeeded;
                            let used = &job.usage;
                            let tokens = used
                                .input_tokens
                                .map(|i| i + used.output_tokens.unwrap_or(0));
                            let error = (!checked).then(|| job.summary.unwrap_or_default());
                            (checked, passed, tokens, error)
                        }
                        Err(e) => (false, false, None, Some(format!("{e:#}"))),
                    };
                    let verdict = if passed { "pass" } else { "FAIL" };
                    writeln!(
                        out,
                        "{verdict}  {:<10} {cli:<8} {arm:<8} {seconds}s",
                        task.name
                    )?;
                    all.push(Outcome {
                        task: task.name.clone(),
                        arm: (*arm).to_string(),
                        cli,
                        model: options.model.clone(),
                        run: round,
                        checked,
                        passed,
                        tokens,
                        seconds,
                        error,
                    });
                    fs::write(results, serde_json::to_vec_pretty(&all)?)?;
                }
            }
        }
    }
    summarise(&all, out)?;
    writeln!(out, "results: {}", results.display())?;
    Ok(all)
}

/// Pass rate and median tokens by worker and arm.
pub fn summarise(all: &[Outcome], out: &mut impl Write) -> Result<()> {
    let mut groups: BTreeMap<(&str, &str), Vec<&Outcome>> = BTreeMap::new();
    for o in all {
        groups.entry((&o.cli, &o.arm)).or_default().push(o);
    }
    writeln!(
        out,
        "\n{:<8}  {:<8}  PASSED  MEDIAN TOKENS  MEDIAN SECONDS",
        "CLI", "ARM"
    )?;
    for ((cli, arm), runs) in groups {
        let passed = runs.iter().filter(|o| o.passed).count();
        let median = |mut v: Vec<u64>| {
            v.sort_unstable();
            v.get(v.len() / 2).copied()
        };
        let tokens = median(runs.iter().filter_map(|o| o.tokens).collect())
            .map_or_else(|| "-".to_string(), |t| t.to_string());
        let seconds = median(runs.iter().map(|o| o.seconds).collect()).unwrap_or(0);
        writeln!(
            out,
            "{cli:<8}  {arm:<8}  {passed:>3}/{:<2}  {tokens:>13}  {seconds:>14}",
            runs.len()
        )?;
    }
    Ok(())
}

/// `pitcrew bench run`.
pub async fn command(
    dir: &Path,
    tasks_dir: Option<&Path>,
    clis: &[String],
    only: &[String],
    options: &Options,
    out: &mut impl Write,
) -> Result<()> {
    if let Some(bad) = options.arms.iter().find(|a| !ARMS.contains(&a.as_str())) {
        bail!("`{bad}` is not an arm; use {}", ARMS.join(" or "));
    }
    let repo = Repo::discover(dir)?;
    let root = repo.root();
    let config = if root.join("pitcrew.toml").exists() {
        commands::open(root)?.1.config
    } else {
        Config::default()
    };
    let mut all = tasks(&tasks_dir.map_or_else(|| root.join("bench/tasks"), Path::to_path_buf))?;
    if !only.is_empty() {
        all.retain(|t| only.contains(&t.name));
        if all.is_empty() {
            bail!("no task has that name");
        }
    }
    let workers: Vec<_> = commands::runners(&config)
        .into_iter()
        .filter(|r| clis.is_empty() || clis.iter().any(|c| c == r.name()))
        .collect();
    if workers.is_empty() {
        bail!("no such worker is turned on; see `pitcrew doctor`");
    }
    let arms = if options.arms.is_empty() {
        ARMS.len()
    } else {
        options.arms.len()
    };
    let total = all.len() * workers.len() * arms * options.runs.max(1) as usize;
    writeln!(out, "{total} run(s); each one uses your allowance")?;
    let results = root.join(format!(".pitcrew/results/bench-{}.json", now_ms()));
    run(&config, &all, &workers, options, &results, out).await?;
    Ok(())
}
