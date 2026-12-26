//! `pitcrew run`: one goal in, a merged change out, with every CLI you have
//! working on it.
//!
//! One CLI splits the goal into cards. Cards that don't depend on each other or
//! share files go out at once, spread over the CLIs. Another vendor reviews each
//! change, and it is merged. A CLI that is signed out, at its limit or failing
//! loses the card to another one.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use pitcrew_core::config::{BUILT_IN_CLIS, RoutePick};
use pitcrew_core::{
    Acceptance, CardKind, Config, Difficulty, ErrorCode, Job, JobStatus, Permission, Risk,
    TaskCard, verify,
};
use pitcrew_git::Repo;
use pitcrew_runners::{RunRequest, Runner, SignedIn};
use pitcrew_store::now_ms;
use serde::Deserialize;
use tokio::sync::mpsc;
use ulid::Ulid;

use crate::commands;
use crate::jobs::{Approver, JobManager};

/// How often the state of the work is looked at.
const PERIOD: Duration = Duration::from_millis(300);
/// How long a CLI is left alone after a limit that doesn't say when it resets.
const REST_MS: u64 = 30 * 60 * 1000;
/// Times one CLI is asked to review a change before going on without it.
const REVIEW_TRIES: u32 = 2;
/// Times the planner is asked again when its plan can't be used.
const PLAN_TRIES: usize = 2;

/// What `pitcrew run` was asked for.
// Each is a command-line switch of its own.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The CLI that plans; the configured hub when absent.
    pub planner: Option<String>,
    /// Only these CLIs; every one that is signed in when empty.
    pub with: Vec<String>,
    /// Models by CLI.
    pub models: BTreeMap<String, String>,
    /// Merge everything without asking.
    pub yes: bool,
    /// Merge without a second CLI's review.
    pub no_review: bool,
    /// Print the plan and stop.
    pub plan_only: bool,
    /// Give the workers full access, whatever `pitcrew.toml` says.
    pub full: bool,
}

/// The settings for a run: every CLI taking part may work, the planner too.
#[must_use]
pub fn settings(base: &Config, options: &Options) -> Config {
    let mut config = base.clone();
    let mut names: BTreeSet<String> = options.with.iter().cloned().collect();
    names.extend(options.planner.clone());
    names.insert(base.hub.clone());
    for name in names {
        let settings = config.runners.entry(name).or_default();
        settings.enabled = Some(true);
    }
    // Nobody is the hub here: pitcrew itself hands out the work.
    config.hub = "pitcrew".into();
    if options.full {
        config.permissions.default = Permission::Full;
        config.permissions.allow_full = true;
    }
    config
}

/// A card as the planner writes it.
#[derive(Debug, Deserialize)]
struct Draft {
    id: String,
    title: String,
    goal: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    commands: Vec<String>,
    #[serde(default)]
    criteria: Vec<String>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    difficulty: Option<Difficulty>,
}

#[derive(Debug, Deserialize)]
struct Plan {
    cards: Vec<Draft>,
}

fn plan_prompt(goal: &str, workers: usize, allow: &[String]) -> String {
    let commands = if allow.is_empty() {
        "No commands may be run here, so leave `commands` empty and write `criteria`.".to_string()
    } else {
        format!(
            "Each command must start with one of: {}. No shell syntax such as && or pipes.",
            allow.join("; ")
        )
    };
    format!(
        "You are planning work for {workers} coding agent(s) that work at the same time, each in \
         its own copy of this project. Read what you need from the project, but change nothing.\n\n\
         Goal:\n{goal}\n\n\
         Split it so the agents can work at the same time: parts that don't need each other, such \
         as separate modules, go in separate cards. Keep code and its own tests in one card, and \
         use a single card only when the goal has one part. An agent sees only its own card, so put everything it needs in `goal`. Cards that change the same \
         file must depend on one another; everything else should be independent so it can run at \
         the same time. Every card needs at least one command or criterion.\n{commands}\n\n\
         End your answer with only this JSON, and nothing after it:\n\
         {{\"cards\": [{{\"id\": \"1\", \"title\": \"short name\", \"goal\": \"what to do\", \
         \"files\": [\"path/it/changes\"], \"commands\": [\"check to run\"], \
         \"criteria\": [\"what a reviewer checks\"], \"depends_on\": [], \
         \"difficulty\": \"trivial | routine | hard\"}}]}}\n"
    )
}

/// The plan in a planner's answer: the last JSON object that has cards.
fn read_plan(text: &str) -> Result<Plan> {
    text.match_indices('{')
        .find_map(|(at, _)| {
            let mut values =
                serde_json::Deserializer::from_str(text.get(at..)?).into_iter::<Plan>();
            values.next()?.ok()
        })
        .filter(|plan| !plan.cards.is_empty())
        .context("there was no usable JSON plan in the answer")
}

/// Turns drafts into cards whose ids no earlier run has used.
fn cards(plan: Plan, run: &str, allow: &[String]) -> Result<Vec<TaskCard>> {
    let ids: BTreeMap<String, String> = plan
        .cards
        .iter()
        .enumerate()
        .map(|(i, d)| (d.id.clone(), format!("{run}-{}", i + 1)))
        .collect();
    if ids.len() != plan.cards.len() {
        bail!("two cards have the same id");
    }
    let mut out = Vec::new();
    for draft in plan.cards {
        let depends_on = draft
            .depends_on
            .iter()
            .map(|d| {
                ids.get(d)
                    .cloned()
                    .with_context(|| format!("card `{}` depends on unknown card `{d}`", draft.id))
            })
            .collect::<Result<Vec<_>>>()?;
        for command in &draft.commands {
            verify::check(command, allow).with_context(|| format!("card `{}`", draft.id))?;
        }
        let card = TaskCard {
            id: ids[&draft.id].clone(),
            title: draft.title,
            goal: draft.goal,
            context_refs: Vec::new(),
            files_in_scope: draft.files,
            acceptance: Acceptance {
                commands: draft.commands,
                criteria: draft.criteria,
            },
            difficulty: match draft.difficulty {
                // The planner is not waiting for the hard ones; a worker takes them.
                Some(Difficulty::Architectural) => Difficulty::Hard,
                other => other.unwrap_or(Difficulty::Routine),
            },
            risk: Risk::Low,
            depends_on,
            target: None,
            contracts: Vec::new(),
            do_not_change: Vec::new(),
            kind: CardKind::default(),
            epic: None,
            frozen_tests: Vec::new(),
            backlog_goal: None,
        };
        card.validate()?;
        out.push(card);
    }
    // Walk the dependencies; whatever can't be reached waits on itself.
    let mut done: BTreeSet<&str> = BTreeSet::new();
    while let Some(next) = out.iter().find(|c| {
        !done.contains(c.id.as_str()) && c.depends_on.iter().all(|d| done.contains(d.as_str()))
    }) {
        done.insert(&next.id);
    }
    if done.len() != out.len() {
        bail!("the cards depend on each other in a circle");
    }
    Ok(out)
}

/// Asks one CLI after another for a plan until one gives a usable one.
async fn plan(
    workers: &[Arc<dyn Runner>],
    root: &Path,
    config: &Config,
    options: &Options,
    goal: &str,
    out: &mut impl Write,
) -> Result<Vec<TaskCard>> {
    let run = format!(
        "R{}",
        Ulid::generate().to_string().get(4..10).unwrap_or("0")
    );
    let ask = plan_prompt(goal, workers.len(), &config.verify.allow);
    for worker in workers {
        let name = worker.name().to_string();
        let mut prompt = ask.clone();
        for _ in 0..PLAN_TRIES {
            writeln!(out, "plan    {name} is planning")?;
            let request = RunRequest {
                prompt: prompt.clone(),
                cwd: root.to_path_buf(),
                model: options.models.get(&name).cloned(),
                permission: Permission::ReadOnly,
                resume: None,
                timeout: Duration::from_secs(60 * u64::from(config.runner(&name).timeout_minutes)),
                commands: Vec::new(),
            };
            let (events, mut received) = mpsc::channel(64);
            let outcome = match worker.start(request, events).await {
                Ok(handle) => {
                    let stop = handle.canceller();
                    loop {
                        tokio::select! {
                            event = received.recv() => if event.is_none() { break },
                            _ = tokio::signal::ctrl_c() => {
                                stop.cancel();
                                bail!("stopped");
                            }
                        }
                    }
                    handle.wait().await
                }
                Err(e) => {
                    writeln!(out, "plan    {name} can't plan: {e}")?;
                    break;
                }
            };
            if let Some((_, why)) = outcome.error {
                writeln!(out, "plan    {name} can't plan: {}", first_line(&why))?;
                break;
            }
            let answer = outcome.final_text.unwrap_or_default();
            match read_plan(&answer).and_then(|p| cards(p, &run, &config.verify.allow)) {
                Ok(cards) => return Ok(cards),
                Err(why) => {
                    writeln!(out, "plan    {name}'s plan can't be used: {why:#}")?;
                    prompt = format!("{ask}\nYour last plan could not be used: {why:#}\n");
                }
            }
        }
    }
    bail!("no CLI produced a usable plan")
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

/// Where one card is.
#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Waiting,
    Building(Ulid),
    /// The finished build, and the review of it.
    Reviewing(Ulid, Ulid),
    /// Built; its review is decided or can't be had.
    Ready(Ulid),
    Merged,
    /// Left for the user to decide, with the job.
    Held(Ulid),
    Failed(String),
}

struct Work {
    card: TaskCard,
    stage: Stage,
    /// CLIs that failed this card, with how often.
    failed: BTreeMap<String, u32>,
    tries: u32,
    feedback: Option<String>,
    author: String,
    reviewer: Option<String>,
    /// Reviewers that gave no answer, with how often.
    silent: BTreeMap<String, u32>,
}

impl Work {
    fn gave_up_on(&self, reviewer: &str) -> bool {
        self.silent.get(reviewer).copied().unwrap_or(0) >= REVIEW_TRIES
    }
}

struct Pool {
    /// Jobs each CLI may run at once.
    slots: BTreeMap<String, usize>,
    /// CLIs to leave alone, until when.
    resting: BTreeMap<String, u64>,
    /// Cards given to each, to spread them.
    given: BTreeMap<String, usize>,
}

impl Pool {
    fn usable(&self, cli: &str) -> bool {
        self.resting.get(cli).is_none_or(|until| *until <= now_ms())
    }

    /// Whether every CLI is out for good.
    fn all_gone(&self) -> bool {
        self.slots
            .keys()
            .all(|c| self.resting.get(c) == Some(&u64::MAX))
    }
}

/// How a finished run went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Cards merged.
    pub merged: usize,
    /// Cards waiting for you to merge them.
    pub held: usize,
    /// Cards that failed or never started.
    pub failed: usize,
}

/// Works through `cards` with `jobs`. `ask` is called for a change that the
/// project's own rules leave to you.
pub async fn work(
    jobs: &Arc<JobManager>,
    config: &Config,
    clis: &[String],
    cards: Vec<TaskCard>,
    options: &Options,
    ask: &mut dyn FnMut(&Job) -> bool,
    out: &mut impl Write,
) -> Result<Report> {
    for card in &cards {
        jobs.create_card(card)?;
    }
    let mut run = Run {
        jobs,
        config,
        options,
        pool: Pool {
            slots: clis
                .iter()
                .map(|c| (c.clone(), config.runner(c).max_parallel as usize))
                .collect(),
            resting: BTreeMap::new(),
            given: BTreeMap::new(),
        },
        work: cards
            .into_iter()
            .map(|card| Work {
                card,
                stage: Stage::Waiting,
                failed: BTreeMap::new(),
                tries: 0,
                feedback: None,
                author: String::new(),
                reviewer: None,
                silent: BTreeMap::new(),
            })
            .collect(),
    };
    loop {
        for i in 0..run.work.len() {
            run.step(i, ask, out).await?;
        }
        run.hand_out(out)?;
        if run.finished() {
            break;
        }
        tokio::select! {
            () = tokio::time::sleep(PERIOD) => {}
            _ = tokio::signal::ctrl_c() => {
                run.stop().await;
                bail!("stopped; finished changes are in `pitcrew inbox`");
            }
        }
    }
    run.report(out)
}

struct Run<'a> {
    jobs: &'a Arc<JobManager>,
    config: &'a Config,
    options: &'a Options,
    pool: Pool,
    work: Vec<Work>,
}

impl Run<'_> {
    /// Jobs of this run that `cli` is busy with.
    fn busy(&self, cli: &str) -> usize {
        self.work
            .iter()
            .filter(|w| match w.stage {
                Stage::Building(_) => w.author == cli,
                Stage::Reviewing(..) => w.reviewer.as_deref() == Some(cli),
                _ => false,
            })
            .count()
    }

    fn model(&self, cli: &str, difficulty: Difficulty) -> Option<String> {
        self.options.models.get(cli).cloned().or_else(|| {
            self.config
                .route(difficulty)
                .into_iter()
                .find_map(|pick| match pick {
                    RoutePick::Model { cli: c, model } if c == cli => Some(model),
                    _ => None,
                })
        })
    }

    /// The best free CLI for a card: one that hasn't failed it, then the least
    /// busy, then the configured order. A hard card puts the order first.
    fn pick(&self, work: &Work) -> Option<String> {
        let route = self.config.route(work.card.difficulty);
        self.pool
            .slots
            .iter()
            .filter(|(cli, slots)| self.pool.usable(cli) && self.busy(cli) < **slots)
            .min_by_key(|(cli, _)| {
                let order = route
                    .iter()
                    .position(|p| p.cli() == cli.as_str())
                    .unwrap_or(route.len());
                let failed = work.failed.get(*cli).copied().unwrap_or(0);
                let load = self.busy(cli);
                let given = self.pool.given.get(*cli).copied().unwrap_or(0);
                if work.card.difficulty == Difficulty::Hard {
                    (failed, order, load, given)
                } else {
                    (failed, load, given, order)
                }
            })
            .map(|(cli, _)| cli.clone())
    }

    /// A free CLI of another vendor than the author's.
    fn pick_reviewer(&self, work: &Work) -> Option<String> {
        let author = self.config.vendor(&work.author);
        self.pool
            .slots
            .iter()
            .filter(|(cli, slots)| self.pool.usable(cli) && self.busy(cli) < **slots)
            .filter(|(cli, _)| self.config.vendor(cli) != author && !work.gave_up_on(cli))
            .min_by_key(|(cli, _)| self.busy(cli))
            .map(|(cli, _)| cli.clone())
    }

    /// Whether a review could still be had, now or once a CLI is free again.
    fn review_possible(&self, work: &Work) -> bool {
        let author = self.config.vendor(&work.author);
        self.pool.slots.keys().any(|cli| {
            self.pool.usable(cli) && self.config.vendor(cli) != author && !work.gave_up_on(cli)
        })
    }

    /// Starts every card that can start.
    fn hand_out(&mut self, out: &mut impl Write) -> Result<()> {
        for i in 0..self.work.len() {
            if self.work[i].stage != Stage::Waiting {
                continue;
            }
            let state = |id: &String| {
                self.work
                    .iter()
                    .find(|w| w.card.id == *id)
                    .map(|w| &w.stage)
            };
            let needs = &self.work[i].card.depends_on;
            if let Some(dead) = needs
                .iter()
                .find(|d| matches!(state(d), Some(Stage::Failed(_) | Stage::Held(_))))
            {
                let why = format!("{dead} was not merged");
                self.work[i].stage = Stage::Failed(why);
                continue;
            }
            if !needs.iter().all(|d| state(d) == Some(&Stage::Merged)) {
                continue;
            }
            // Two workers in one file would only make a conflict.
            let files = &self.work[i].card.files_in_scope;
            let clash = self.work.iter().any(|w| {
                matches!(
                    w.stage,
                    Stage::Building(_) | Stage::Reviewing(..) | Stage::Ready(_)
                ) && w.card.files_in_scope.iter().any(|f| files.contains(f))
            });
            if clash {
                continue;
            }
            if self.pool.all_gone() {
                self.work[i].stage = Stage::Failed("no CLI is left to do it".into());
                continue;
            }
            let Some(cli) = self.pick(&self.work[i]) else {
                continue;
            };
            let model = self.model(&cli, self.work[i].card.difficulty);
            let work = &mut self.work[i];
            let told = work.feedback.clone();
            match self.jobs.delegate_told(&work.card.id, &cli, model, told) {
                Ok(job) => {
                    writeln!(
                        out,
                        "build   {} -> {cli}: {}",
                        work.card.id, work.card.title
                    )?;
                    work.author.clone_from(&cli);
                    work.reviewer = None;
                    work.silent.clear();
                    work.stage = Stage::Building(job.id);
                    *self.pool.given.entry(cli).or_default() += 1;
                }
                Err(e) => work.stage = Stage::Failed(e.to_string()),
            }
        }
        Ok(())
    }

    /// Moves one card on, if something about it changed.
    async fn step(
        &mut self,
        i: usize,
        ask: &mut dyn FnMut(&Job) -> bool,
        out: &mut impl Write,
    ) -> Result<()> {
        match self.work[i].stage.clone() {
            Stage::Building(id) => {
                if let Some(job) = self.jobs.settled(id)? {
                    self.built(i, &job, out).await?;
                }
            }
            Stage::Reviewing(build, review) => {
                if let Some(job) = self.jobs.settled(review)? {
                    self.reviewed(i, build, &job, out)?;
                }
            }
            Stage::Ready(id) => self.settle(i, id, ask, out).await?,
            _ => {}
        }
        Ok(())
    }

    /// Takes a CLI out of the run for a while, or for good.
    fn rest(&mut self, cli: &str, until: u64, why: &str, out: &mut impl Write) -> Result<()> {
        if self.pool.resting.get(cli).copied().unwrap_or(0) < until {
            let long = if until == u64::MAX {
                "out for this run".to_string()
            } else {
                let minutes = until.saturating_sub(now_ms()).div_ceil(60_000);
                format!("resting for {minutes} min")
            };
            writeln!(out, "cli     {cli} is {long}: {}", first_line(why))?;
            self.pool.resting.insert(cli.to_string(), until);
        }
        Ok(())
    }

    /// Whether a failure was the CLI's state and not the work; if so it rests.
    fn blame_cli(&mut self, job: &Job, out: &mut impl Write) -> Result<bool> {
        let why = job.summary.clone().unwrap_or_default();
        let until = match job.error {
            Some(
                ErrorCode::AuthRequired | ErrorCode::CliMissing | ErrorCode::CliVersionUnsupported,
            ) => u64::MAX,
            Some(ErrorCode::RateLimited | ErrorCode::QuotaExhausted) => now_ms() + REST_MS,
            _ => return Ok(false),
        };
        self.rest(&job.cli, until, &why, out)?;
        Ok(true)
    }

    async fn built(&mut self, i: usize, job: &Job, out: &mut impl Write) -> Result<()> {
        let id = self.work[i].card.id.clone();
        match job.status {
            // Approved by your charter already.
            JobStatus::Merged => self.work[i].stage = Stage::Merged,
            JobStatus::Succeeded | JobStatus::Approved => {
                writeln!(out, "built   {id} by {}", job.cli)?;
                self.work[i].stage = Stage::Ready(job.id);
            }
            JobStatus::Paused => {
                let until = job.resume_at_ms.unwrap_or_else(|| now_ms() + REST_MS);
                self.rest(&job.cli, until, "usage limit reached", out)?;
                let other = self.pool.slots.keys().any(|c| self.pool.usable(c));
                // With nobody else to turn to, it continues here after the limit.
                if other {
                    self.jobs.cancel(job.id)?;
                    // It reads as paused until it has noticed.
                    while self
                        .jobs
                        .settled(job.id)?
                        .is_none_or(|j| j.status == JobStatus::Paused)
                    {
                        tokio::time::sleep(PERIOD).await;
                    }
                    self.work[i].stage = Stage::Waiting;
                }
            }
            _ => {
                if self.blame_cli(job, out)? {
                    self.work[i].stage = Stage::Waiting;
                } else {
                    let why = self.jobs.feedback_for(job);
                    self.retry(i, &job.cli, why, out)?;
                }
            }
        }
        Ok(())
    }

    /// Sends a card back to be done again, by another CLI if there is one.
    fn retry(&mut self, i: usize, cli: &str, why: String, out: &mut impl Write) -> Result<()> {
        let most = u32::try_from(self.pool.slots.len()).unwrap_or(1).max(2) + 1;
        let work = &mut self.work[i];
        *work.failed.entry(cli.to_string()).or_default() += 1;
        work.tries += 1;
        writeln!(
            out,
            "again   {} by {cli}: {}",
            work.card.id,
            first_line(&why)
        )?;
        work.stage = if work.tries >= most {
            Stage::Failed(format!("{} tries failed: {}", work.tries, first_line(&why)))
        } else {
            work.feedback = Some(why);
            Stage::Waiting
        };
        Ok(())
    }

    fn reviewed(
        &mut self,
        i: usize,
        build: Ulid,
        review: &Job,
        out: &mut impl Write,
    ) -> Result<()> {
        let id = self.work[i].card.id.clone();
        if review.status != JobStatus::Succeeded {
            self.blame_cli(review, out)?;
            writeln!(out, "review  {} gave no answer on {id}", review.cli)?;
            *self.work[i].silent.entry(review.cli.clone()).or_default() += 1;
            self.work[i].reviewer = None;
            self.work[i].stage = Stage::Ready(build);
            return Ok(());
        }
        let Some(job) = self.jobs.settled(build)? else {
            return Ok(());
        };
        if job.status == JobStatus::Rejected {
            let why = self.jobs.feedback_for(&job);
            let author = self.work[i].author.clone();
            writeln!(out, "review  {} rejected {id}", review.cli)?;
            return self.retry(i, &author, why, out);
        }
        writeln!(out, "review  {} approved {id}", review.cli)?;
        self.work[i].stage = Stage::Ready(build);
        Ok(())
    }

    /// Gets a built card its review, then merges it.
    async fn settle(
        &mut self,
        i: usize,
        id: Ulid,
        ask: &mut dyn FnMut(&Job) -> bool,
        out: &mut impl Write,
    ) -> Result<()> {
        let Some(job) = self.jobs.settled(id)? else {
            return Ok(());
        };
        let card = self.work[i].card.id.clone();
        let approved = job.reviews.iter().any(|r| r.approve);
        if !approved && !self.options.no_review && self.review_possible(&self.work[i]) {
            // All reviewers busy: look again next time.
            if let Some(cli) = self.pick_reviewer(&self.work[i]) {
                let model = self.model(&cli, self.work[i].card.difficulty);
                match self.jobs.review(id, &cli, model) {
                    Ok(review) => {
                        self.work[i].reviewer = Some(cli);
                        self.work[i].stage = Stage::Reviewing(id, review.id);
                    }
                    Err(e) => {
                        writeln!(out, "review  {cli} can't review {card}: {e}")?;
                        self.work[i].silent.insert(cli, REVIEW_TRIES);
                    }
                }
            }
            return Ok(());
        }
        // The project's rules leave these to you: high risk, and medium without a review.
        let yours = job.risk == Some(Risk::High) || (job.risk == Some(Risk::Medium) && !approved);
        if yours && !self.options.yes && !ask(&job) {
            writeln!(out, "held    {card} waits for you: pitcrew apply {id}")?;
            self.work[i].stage = Stage::Held(id);
            return Ok(());
        }
        let who = if yours {
            Approver::Founder
        } else {
            Approver::Hub
        };
        match self.jobs.apply(id, who).await {
            Ok(()) => {
                let by = if approved { "reviewed" } else { "not reviewed" };
                writeln!(out, "merged  {card} ({by})")?;
                self.work[i].stage = Stage::Merged;
            }
            // Someone else's merge got in the way: do it again on top of that.
            Err(e) => {
                let author = self.work[i].author.clone();
                self.retry(i, &author, format!("it could not be merged: {e}"), out)?;
            }
        }
        Ok(())
    }

    fn finished(&self) -> bool {
        self.work
            .iter()
            .all(|w| matches!(w.stage, Stage::Merged | Stage::Held(_) | Stage::Failed(_)))
    }

    async fn stop(&self) {
        let running: Vec<Ulid> = self
            .work
            .iter()
            .filter_map(|w| match w.stage {
                Stage::Building(id) | Stage::Reviewing(_, id) => Some(id),
                _ => None,
            })
            .collect();
        for id in &running {
            // One that just ended needs no stopping.
            let _ = self.jobs.cancel(*id);
        }
        for id in running {
            let _ = self.jobs.wait(id, Duration::from_secs(10)).await;
        }
    }

    fn report(&self, out: &mut impl Write) -> Result<Report> {
        let mut report = Report {
            merged: 0,
            held: 0,
            failed: 0,
        };
        let mut text = String::new();
        for w in &self.work {
            let how = match &w.stage {
                Stage::Merged => {
                    report.merged += 1;
                    let by = w
                        .reviewer
                        .as_ref()
                        .map_or_else(String::new, |r| format!(", reviewed by {r}"));
                    format!("merged, built by {}{by}", w.author)
                }
                Stage::Held(id) => {
                    report.held += 1;
                    format!("waits for you: pitcrew apply {id}")
                }
                Stage::Failed(why) => {
                    report.failed += 1;
                    format!("FAILED: {why}")
                }
                _ => String::new(),
            };
            // Writing to a String can't fail.
            let _ = writeln!(text, "  {:<10} {} - {how}", w.card.id, w.card.title);
        }
        writeln!(
            out,
            "\n{} merged, {} waiting for you, {} failed\n{text}",
            report.merged, report.held, report.failed
        )?;
        Ok(report)
    }
}

/// Asks on the terminal whether to merge a change. No terminal means no.
fn confirm(job: &Job) -> bool {
    use std::io::IsTerminal as _;
    if !std::io::stdin().is_terminal() {
        return false;
    }
    let risk = job
        .risk
        .map_or_else(String::new, |r| format!("{r:?}").to_lowercase());
    let mut err = std::io::stderr();
    // If the question can't be shown, the answer below is still read.
    let _ = write!(
        err,
        "merge {} by {}? {risk} risk: {} [y/N] ",
        job.card_id,
        job.cli,
        job.risk_reasons.join("; ")
    );
    let _ = err.flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// `pitcrew run`.
pub async fn command(
    dir: &Path,
    goal: &str,
    options: &Options,
    out: &mut impl Write,
) -> Result<()> {
    let goal = goal.trim();
    if goal.is_empty() {
        bail!("say what to do: pitcrew run \"add a health check endpoint\"");
    }
    let repo = Repo::discover(dir)?;
    let root = repo.root().to_path_buf();
    if !root.join("pitcrew.toml").exists() {
        commands::init(&root, None, false, &mut std::io::sink())?;
        writeln!(out, "setup   wrote pitcrew.toml with the defaults")?;
    }
    let base = commands::open(&root)?.1.config;
    let config = settings(&base, options);
    let asked_for = |name: &str| options.with.iter().any(|w| w == name);
    if let Some(bad) = options
        .with
        .iter()
        .chain(&options.planner)
        .find(|n| !BUILT_IN_CLIS.contains(&n.as_str()) && !base.runners.contains_key(*n))
    {
        bail!("`{bad}` is not a CLI pitcrew knows; add [runners.{bad}] to pitcrew.toml");
    }

    let mut workers: Vec<Arc<dyn Runner>> = Vec::new();
    let mut planners: Vec<Arc<dyn Runner>> = Vec::new();
    let first = options.planner.as_ref().unwrap_or(&base.hub);
    for runner in commands::runners(&config) {
        let name = runner.name().to_string();
        let plans = name == *first;
        let builds = options.with.is_empty() || asked_for(&name);
        if !plans && !builds {
            continue;
        }
        let probe = runner.probe().await;
        if !probe.installed || probe.signed_in == SignedIn::No {
            let why = if probe.installed {
                "not signed in"
            } else {
                "not installed"
            };
            writeln!(out, "cli     {name} left out: {why}")?;
            continue;
        }
        if plans {
            planners.insert(0, Arc::clone(&runner));
        } else {
            planners.push(Arc::clone(&runner));
        }
        if builds {
            workers.push(runner);
        }
    }
    if workers.is_empty() {
        bail!("no CLI is ready to work; see `pitcrew doctor`");
    }
    let names: Vec<String> = workers.iter().map(|w| w.name().to_string()).collect();
    writeln!(out, "cli     working with {}", names.join(", "))?;

    let cards = plan(&planners, &root, &config, options, goal, out).await?;
    for card in &cards {
        let after = if card.depends_on.is_empty() {
            String::new()
        } else {
            format!(" (after {})", card.depends_on.join(", "))
        };
        writeln!(out, "card    {} {}{after}", card.id, card.title)?;
    }
    if options.plan_only {
        return Ok(());
    }
    let jobs = JobManager::open(repo, config.clone(), workers)?;
    jobs.set_hub_client("pitcrew run");
    let report = work(&jobs, &config, &names, cards, options, &mut confirm, out).await?;
    if report.failed > 0 {
        bail!("{} card(s) were not finished", report.failed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_found_after_other_text_and_gets_fresh_ids() {
        let text = "I looked at {this}.\n```json\n{\"cards\": [\
            {\"id\": \"a\", \"title\": \"A\", \"goal\": \"g\", \"criteria\": [\"c\"]},\
            {\"id\": \"b\", \"title\": \"B\", \"goal\": \"g\", \"commands\": [\"npm test\"], \
             \"depends_on\": [\"a\"], \"difficulty\": \"hard\"}]}\n```";
        let allow = vec!["npm test".to_string()];
        let made = cards(read_plan(text).unwrap(), "R1", &allow).unwrap();
        assert_eq!(made[1].id, "R1-2");
        assert_eq!(made[1].depends_on, ["R1-1"]);
        // A command that isn't allowed goes back to the planner.
        assert!(cards(read_plan(text).unwrap(), "R1", &[]).is_err());
        assert!(read_plan("no plan").is_err());
    }

    #[test]
    fn cards_that_wait_for_each_other_are_refused() {
        let text = "{\"cards\": [\
            {\"id\": \"a\", \"title\": \"A\", \"goal\": \"g\", \"criteria\": [\"c\"], \"depends_on\": [\"b\"]},\
            {\"id\": \"b\", \"title\": \"B\", \"goal\": \"g\", \"criteria\": [\"c\"], \"depends_on\": [\"a\"]}]}";
        assert!(cards(read_plan(text).unwrap(), "R1", &[]).is_err());
    }
}
