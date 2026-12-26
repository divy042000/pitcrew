//! Runs cards as jobs: queue, worktree, worker, acceptance commands, result.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use pitcrew_brain::{BoardEntry, write_board, write_summary};
use pitcrew_core::backlog::{Facts, backlog_may_start};
use pitcrew_core::calibrate::prefer_warm;
use pitcrew_core::experiment::{Verdict, decide, in_control, label, pairs};
use pitcrew_core::ledger::{escalation_rate, expected_tokens, staff_record};
use pitcrew_core::org::{RoleKind, available_staff, entry_levels};
use pitcrew_core::quota::{Window, weigh};
use pitcrew_core::review::parse_verdict;
use pitcrew_core::risk::{Change, classify, is_within};
use pitcrew_core::verify;
use pitcrew_core::{
    Autonomy, CardKind, Config, ErrorCode, Event, Job, JobStatus, LedgerEntry, Permission, Purpose,
    Review, Risk, TaskCard, Usage,
};
use pitcrew_git::{DiffStat, GitError, Repo, WORKTREE_DIR, Worktree};
use pitcrew_router::{Arm, pick};
use pitcrew_runners::probe::find_program;
use pitcrew_runners::process::{self, End, Spec};
use pitcrew_runners::{Outcome, RunRequest, Runner};
use pitcrew_store::{JobFilter, LogError, Record, RunLog, Store, StoreError, now_ms};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use ulid::Ulid;

use crate::map::ExplorationMap;

/// Cards looked at when judging how often a level escalates.
const ESCALATION_WINDOW: usize = 20;
/// Above this share of cards escalating, a level is skipped for that kind of card.
const ESCALATION_LIMIT: f64 = 0.3;

/// While this file exists, no job starts.
pub const PAUSE_FILE: &str = ".pitcrew/paused";
/// How often a waiting job looks for the pause file.
const PAUSE_CHECK: Duration = Duration::from_millis(200);
/// Longest a worker may run.
/// Longest one acceptance command may run.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Longest summary handed to the hub, to protect its context.
const SUMMARY_CHARS: usize = 6_000;
/// Longest brain file copied into a worker's prompt.
const REF_CHARS: usize = 8_000;
/// Characters of a diff given to a reviewer.
const DIFF_CHARS: usize = 20_000;
/// Output lines kept from each acceptance command.
const TAIL_LINES: usize = 20;
/// How often a running job shows that it is alive.
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(10);
/// A job that has shown nothing for this long belongs to a pitcrew that stopped.
const ORPHAN_AFTER_MS: u64 = 60_000;
/// Stops the heartbeat when the job stops, however it stops.
struct Beat(tokio::task::JoinHandle<()>);

impl Drop for Beat {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How often the scheduler looks for cards that are ready.
const SCHEDULER_PERIOD: Duration = Duration::from_secs(2);
/// Tokens a card is expected to use before pitcrew has seen any like it.
const DEFAULT_CARD_TOKENS: u64 = 20_000;
/// The share of a CLI's estimated allowance the scheduler leaves unused.
const WINDOW_MARGIN: f64 = 0.15;
/// Wait after a usage limit when the CLI doesn't say when it resets.
const DEFAULT_PAUSE_MS: u64 = 60 * 60 * 1000;
/// How long a worker that is signed out or missing is left alone.
const UNUSABLE_MS: u64 = 5 * 60 * 1000;
/// Pauses after which a job gives up.
const MAX_PAUSES: u32 = 20;
/// What a worker is told when it continues after a usage limit.
const CONTINUE: &str = "Continue the task. You stopped at a usage limit; your work so far is \
    saved in this folder. Do not commit, and end with a summary of at most 10 lines.";

/// Why a request was refused.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    /// The card doesn't exist or isn't valid.
    #[error("{0}")]
    Card(String),
    /// The worker can't be used.
    #[error("{0}")]
    Runner(String),
    /// The job isn't in a state that allows this.
    #[error("{0}")]
    State(String),
    /// Git failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The job database failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The log failed.
    #[error(transparent)]
    Log(#[from] LogError),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// How one acceptance command went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct CommandResult {
    /// The command line.
    pub cmd: String,
    /// Exit status; absent if it didn't finish.
    pub exit: Option<i32>,
    /// The end of its output.
    pub tail: String,
}

impl CommandResult {
    fn refused(command: &str, why: String) -> Self {
        Self {
            cmd: command.to_string(),
            exit: None,
            tail: why,
        }
    }
}

/// Runs one checked command in `dir`, without a shell.
async fn run_command(
    command: &str,
    words: Vec<String>,
    dir: &Path,
    cancelled: watch::Receiver<bool>,
) -> Result<CommandResult, JobError> {
    let mut words = words.into_iter();
    let name = words.next().unwrap_or_default();
    let Some(program) = find_program(&name, dir) else {
        let why = format!("`{name}` was not found on PATH");
        return Ok(CommandResult::refused(command, why));
    };
    let spec = Spec {
        program,
        args: words.map(Into::into).collect(),
        cwd: dir.to_path_buf(),
        stdin: None,
        timeout: COMMAND_TIMEOUT,
        keep_env: Vec::new(),
        env: Vec::new(),
    };
    let mut lines: Vec<String> = Vec::new();
    let done = process::run(spec, cancelled, |line| {
        lines.push(line);
        if lines.len() > TAIL_LINES {
            lines.remove(0);
        }
    })
    .await;
    let done = match done {
        Ok(done) => done,
        Err(e) => {
            return Ok(CommandResult::refused(
                command,
                format!("could not start: {e}"),
            ));
        }
    };
    let errors: Vec<&str> = done.stderr.lines().collect();
    let kept = errors.len().saturating_sub(TAIL_LINES);
    lines.extend(errors.into_iter().skip(kept).map(String::from));
    let exit = match done.end {
        End::Exited(code) => code,
        End::TimedOut | End::Cancelled => None,
    };
    Ok(CommandResult {
        cmd: command.to_string(),
        exit,
        tail: clip(&lines.join("\n"), SUMMARY_CHARS),
    })
}

/// Who is asking to merge a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approver {
    /// The hub CLI, through its tools.
    Hub,
    /// A person, at the command line.
    Founder,
    /// The charter, for a kind of work the founder has trusted. It meets the
    /// hub's rules and nothing looser.
    Policy,
}

/// What the hub is told about a job. Never the full transcript.
#[derive(Debug, Clone, Serialize)]
pub struct JobResult {
    /// Job id.
    pub job_id: Ulid,
    /// Card id.
    pub card_id: String,
    /// Worker name.
    pub cli: String,
    /// Model, if one was chosen.
    pub model: Option<String>,
    /// Which try this was.
    pub attempt: u32,
    /// Current status.
    pub status: JobStatus,
    /// The worker's final message or the failure.
    pub summary: Option<String>,
    /// Size of the change.
    pub diffstat: Option<(u64, u64, u64)>,
    /// Acceptance command results.
    pub acceptance: Vec<CommandResult>,
    /// Resources used.
    pub usage: Usage,
    /// When a paused job will continue.
    pub resume_at_ms: Option<u64>,
    /// How risky the change is; `high` needs the founder to merge it.
    pub risk: Option<Risk>,
    /// Why it was rated above low.
    pub risk_reasons: Vec<String>,
    /// Where the change is.
    pub worktree: Option<PathBuf>,
    /// What reviewers from other vendors said.
    pub reviews: Vec<Review>,
}

/// What a warm session may be reused for: worker, model, role and epic.
type SessionKey = (String, Option<String>, Option<String>, String);

/// One warm session.
struct Session {
    id: String,
    /// What the CLI last reported for all of it.
    total: Usage,
    cards: u32,
    tokens: u64,
}

/// How every build prompt ends.
const NO_COMMIT: &str =
    "\nDo not commit; pitcrew commits your changes. End with a summary of at most 10 lines.\n";

/// Told to a worker whose session began in another card's folder.
const NEW_FOLDER: &str = "The earlier task in this session is finished. You are now in a new \
    folder for a new task: use only paths inside the current folder.\n\n";

/// Releases a runner's terminal slot when the run ends.
struct SlotGuard {
    jobs: Arc<JobManager>,
    cli: String,
    n: u32,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut taken = self
            .jobs
            .taken
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(slots) = taken.get_mut(&self.cli) {
            slots.remove(&self.n);
        }
    }
}

/// Runs and tracks jobs for one repository.
pub struct JobManager {
    repo: Repo,
    config: Config,
    store: Store,
    log: RunLog,
    runners: BTreeMap<String, Arc<dyn Runner>>,
    slots: BTreeMap<String, Arc<Semaphore>>,
    active: Mutex<HashMap<Ulid, watch::Sender<bool>>>,
    /// Workers at a usage limit, with when each may be used again.
    limited: Mutex<HashMap<String, u64>>,
    /// Workers that turned out to be signed out or missing, with when to try
    /// each again.
    unusable: Mutex<HashMap<String, u64>>,
    /// Held while a usage window is read, changed and saved.
    windows: Mutex<()>,
    /// When the hub last called a tool, in milliseconds. Background work waits
    /// for it to have been quiet.
    hub_seen_ms: AtomicU64,
    /// Which hub client asked for the work.
    hub_client: Mutex<Option<String>>,
    /// Terminal slot numbers currently held, per runner name.
    taken: Mutex<BTreeMap<String, BTreeSet<u32>>>,
    /// The last job on each CLI that sent a usage meter reading.
    metered: Mutex<HashMap<String, Ulid>>,
    /// Sessions free to take another card, for as long as this process lives.
    sessions: Mutex<HashMap<SessionKey, Session>>,
    /// The charter as it was when this process started. Autonomy only counts
    /// while the approved charter is still exactly this one.
    charter: Option<String>,
}

impl JobManager {
    /// Opens the project in `repo`, keeping data under `.pitcrew/`.
    pub fn open(
        repo: Repo,
        config: Config,
        runners: Vec<Arc<dyn Runner>>,
    ) -> Result<Arc<Self>, JobError> {
        let home = repo.root().join(".pitcrew");
        fs::create_dir_all(home.join("brain/cards"))?;
        let charter = crate::charter::digest(repo.root()).ok();
        let store = Store::open(&home.join("pitcrew.db"))?;
        let log = RunLog::open(&home.join("logs"))?;
        let runners: BTreeMap<_, _> = runners
            .into_iter()
            .map(|r| (r.name().to_string(), r))
            .collect();
        let slots = runners
            .keys()
            .map(|name| {
                let n = config.runner(name).max_parallel as usize;
                (name.clone(), Arc::new(Semaphore::new(n)))
            })
            .collect();
        Ok(Arc::new(Self {
            repo,
            config,
            store,
            log,
            runners,
            slots,
            active: Mutex::default(),
            limited: Mutex::default(),
            unusable: Mutex::default(),
            windows: Mutex::default(),
            hub_seen_ms: AtomicU64::new(now_ms()),
            hub_client: Mutex::default(),
            taken: Mutex::default(),
            metered: Mutex::default(),
            sessions: Mutex::default(),
            charter,
        }))
    }

    /// Records which hub client is connected, so new jobs record who asked for them.
    pub fn set_hub_client(&self, name: &str) {
        *self
            .hub_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(name.to_string());
    }

    fn hub_client(&self) -> Option<String> {
        self.hub_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn take_slot(self: &Arc<Self>, cli: &str) -> SlotGuard {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let slots = taken.entry(cli.to_string()).or_default();
        let n = (1..=u32::MAX).find(|n| !slots.contains(n)).unwrap_or(1);
        slots.insert(n);
        SlotGuard {
            jobs: Arc::clone(self),
            cli: cli.to_string(),
            n,
        }
    }

    fn brain(&self) -> PathBuf {
        self.repo.root().join(".pitcrew/brain")
    }

    fn card_path(&self, id: &str) -> Result<PathBuf, JobError> {
        if !pitcrew_core::card::is_valid_id(id) {
            return Err(JobError::Card(format!("`{id}` is not a valid card id")));
        }
        Ok(self.brain().join("cards").join(format!("{id}.json")))
    }

    /// Refuses a card asking for a command the configuration doesn't allow.
    fn allowed(&self, card: &TaskCard) -> Result<(), JobError> {
        for command in card
            .acceptance
            .commands
            .iter()
            .filter(|c| !c.trim().is_empty())
        {
            verify::check(command, &self.config.verify.allow)
                .map_err(|e| JobError::Card(e.to_string()))?;
        }
        Ok(())
    }

    /// Validates a card and saves it in the brain.
    pub fn create_card(&self, card: &TaskCard) -> Result<(), JobError> {
        card.validate().map_err(|e| JobError::Card(e.to_string()))?;
        self.allowed(card)?;
        let json = serde_json::to_string_pretty(card).map_err(StoreError::Json)?;
        fs::write(self.card_path(&card.id)?, json)?;
        Ok(())
    }

    /// Writes a plan document into the brain: the PRD, an epic or a decision.
    pub fn doc_write(&self, path: &str, text: &str) -> Result<(), JobError> {
        pitcrew_brain::docs::write_doc(&self.brain(), path, text)
            .map_err(|e| JobError::Card(e.to_string()))
    }

    /// Writes `epics/<id>.md` and puts each card in the epic.
    pub fn epic_create(
        &self,
        id: &str,
        title: &str,
        goal: &str,
        card_ids: &[String],
    ) -> Result<(), JobError> {
        if !pitcrew_core::card::is_valid_id(id) {
            return Err(JobError::Card(format!(
                "epic id `{id}` can't be used: use letters, digits, `-` and `_`"
            )));
        }
        // All or nothing: read every card before changing any.
        let mut cards = card_ids
            .iter()
            .map(|c| self.card(c))
            .collect::<Result<Vec<_>, _>>()?;
        let mut text = format!("# {title}\n\n{goal}\n\n## Cards\n\n");
        for card in &cards {
            let _ = writeln!(text, "- `{}`: {}", card.id, card.title);
        }
        self.doc_write(&format!("epics/{id}.md"), &text)?;
        for card in &mut cards {
            card.epic = Some(id.to_string());
            self.create_card(card)?;
        }
        Ok(())
    }

    /// Reads a saved card.
    pub fn card(&self, id: &str) -> Result<TaskCard, JobError> {
        let text = fs::read_to_string(self.card_path(id)?)
            .map_err(|e| JobError::Card(format!("card `{id}` could not be read: {e}")))?;
        let card: TaskCard = serde_json::from_str(&text)
            .map_err(|e| JobError::Card(format!("card `{id}` is not valid: {e}")))?;
        card.validate().map_err(|e| JobError::Card(e.to_string()))?;
        if card.id != id {
            return Err(JobError::Card(format!(
                "card file `{id}` holds card `{}`",
                card.id
            )));
        }
        Ok(card)
    }

    /// The runner for `cli`, if a job may be given to it.
    fn worker(&self, cli: &str) -> Result<Arc<dyn Runner>, JobError> {
        if cli == self.config.hub {
            return Err(JobError::Runner(format!(
                "`{cli}` is the hub, so it can't also be a worker"
            )));
        }
        if self.config.runner(cli).enabled != Some(true) {
            return Err(JobError::Runner(format!(
                "runner `{cli}` is turned off in pitcrew.toml"
            )));
        }
        self.runners.get(cli).cloned().ok_or_else(|| {
            JobError::Runner(format!("runner `{cli}` isn't available in this build"))
        })
    }

    /// Asks `cli` to review a finished job's change. It must be from another
    /// vendor than the author. Returns the review job at once; its answer is
    /// recorded on the reviewed job.
    pub fn review(
        self: &Arc<Self>,
        job_id: Ulid,
        cli: &str,
        model: Option<String>,
    ) -> Result<Job, JobError> {
        let target = self.store.get(job_id)?;
        // An approved change may still get a second opinion before it is merged.
        let open = matches!(target.status, JobStatus::Succeeded | JobStatus::Approved);
        if target.purpose == Purpose::Review || !open {
            return Err(JobError::State(
                "only a finished, successful job can be reviewed".into(),
            ));
        }
        if self.config.vendor(cli) == self.config.vendor(&target.cli) {
            return Err(JobError::Runner(format!(
                "`{cli}` is from the same vendor as the author (`{}`); pick a worker from \
                 another vendor",
                target.cli
            )));
        }
        let runner = self.worker(cli)?;
        let worktree = self
            .worktree_of(&target)
            .ok_or_else(|| JobError::State("this job's worktree is gone".into()))?;
        let card = self.card(&target.card_id)?;
        let mut job = Job::new(target.card_id.clone(), cli, target.attempt);
        job.model = model;
        job.purpose = Purpose::Review;
        job.reviews_job = Some(target.id);
        job.delegated_by = self.hub_client();
        self.store.insert(&job)?;
        self.note(
            &job,
            "status",
            json!({"status": job.status, "cli": cli, "reviews": target.id}),
        )?;

        let (stop, stopped) = watch::channel(false);
        self.active().insert(job.id, stop);
        let manager = Arc::clone(self);
        let started = job.clone();
        tokio::spawn(async move {
            let id = started.id;
            if let Err(error) = manager
                .run_review(started, card, runner, worktree, stopped)
                .await
            {
                manager.fail(id, &error.to_string());
            }
            manager.active().remove(&id);
        });
        Ok(job)
    }

    /// Runs a review and records the verdict on the reviewed job.
    async fn run_review(
        self: &Arc<Self>,
        job: Job,
        card: TaskCard,
        runner: Arc<dyn Runner>,
        worktree: Worktree,
        mut cancelled: watch::Receiver<bool>,
    ) -> Result<(), JobError> {
        let Some(_permit) = self.turn(&job.cli, &mut cancelled).await? else {
            return self.finish(job.id, |j| j.status = JobStatus::Cancelled);
        };
        let slot = self.take_slot(&job.cli);
        let job = self.store.update(job.id, |j| {
            j.status = JobStatus::Running;
            j.started_ms = Some(now_ms());
            j.slot = Some(slot.n);
        })?;
        let outcome = self
            .work(&job, &card, &worktree, runner, &mut cancelled)
            .await?;
        self.count_usage(&job, &outcome);
        let job = self.meter_reading(job, &outcome)?;
        if let Some((code, message)) = outcome.error {
            if matches!(code, ErrorCode::RateLimited | ErrorCode::QuotaExhausted) {
                let until = outcome
                    .resets_at_ms
                    .unwrap_or_else(|| now_ms().saturating_add(DEFAULT_PAUSE_MS));
                self.limit(&job.cli, until);
            }
            return self.finish(job.id, |j| {
                j.status = if code == ErrorCode::Cancelled {
                    JobStatus::Cancelled
                } else {
                    JobStatus::Failed
                };
                j.error = Some(code);
                j.session_id = outcome.session_id;
                j.usage = outcome.usage;
                j.summary = Some(clip(&message, SUMMARY_CHARS));
            });
        }
        let text = outcome.final_text.unwrap_or_default();
        let Some((approve, reasons)) = parse_verdict(&text) else {
            return self.finish(job.id, |j| {
                j.status = JobStatus::Failed;
                j.error = Some(ErrorCode::ParseError);
                j.session_id = outcome.session_id;
                j.usage = outcome.usage;
                j.summary = Some("the reviewer gave no verdict".into());
            });
        };
        let target = job
            .reviews_job
            .ok_or_else(|| JobError::State("a review job names no job to review".into()))?;
        let review = Review {
            review_job: job.id,
            cli: job.cli.clone(),
            vendor: self.config.vendor(&job.cli),
            approve,
            reasons,
        };
        self.finish(job.id, |j| {
            j.status = JobStatus::Succeeded;
            j.session_id = outcome.session_id;
            j.usage = outcome.usage;
            j.summary = Some(clip(&text, SUMMARY_CHARS));
        })?;
        if !approve {
            self.strike(&card, "a reviewer rejected a change");
        }
        let reviewed = self.store.update(target, |t| {
            t.reviews.push(review.clone());
            // A job already merged, cancelled or decided keeps its status.
            if t.status == JobStatus::Succeeded {
                t.status = if review.approve {
                    JobStatus::Approved
                } else {
                    JobStatus::Rejected
                };
            }
        })?;
        self.note(
            &reviewed,
            "review",
            json!({"by": review.cli, "vendor": review.vendor, "approve": review.approve,
                   "reasons": review.reasons}),
        )
    }

    /// Queues a card for a worker and returns at once.
    pub fn delegate(
        self: &Arc<Self>,
        card_id: &str,
        cli: &str,
        model: Option<String>,
    ) -> Result<Job, JobError> {
        self.delegate_with(card_id, cli, model, None, Purpose::Build, None)
    }

    /// Gives a card to a role in the org chart instead of to a named worker. The
    /// job goes to the role's first staff member whose worker is registered,
    /// turned on and not at a usage limit. After two attempts at a level that
    /// failed or were rejected, the card goes up that level's `escalate_to`.
    pub fn delegate_role(self: &Arc<Self>, card_id: &str, role: &str) -> Result<Job, JobError> {
        self.delegate_role_if(card_id, role, &|_| true)
    }

    /// Like [`delegate_role`](Self::delegate_role), but only to staff that `room` accepts.
    fn delegate_role_if(
        self: &Arc<Self>,
        card_id: &str,
        role: &str,
        room: &dyn Fn(&str) -> bool,
    ) -> Result<Job, JobError> {
        const TRIES_PER_LEVEL: usize = 2;
        let roles = &self.config.org;
        if !roles.contains_key(role) {
            return Err(JobError::Runner(format!("no role `{role}` in [org]")));
        }
        let earlier = self.store.list(&JobFilter {
            card_id: Some(card_id.to_string()),
            status: None,
        })?;
        let mut level = role;
        loop {
            let found = &roles[level];
            if found.kind == RoleKind::Principal {
                return Err(JobError::Runner(format!(
                    "`{level}` is a principal; principals work with you and don't take cards"
                )));
            }
            let tried = earlier
                .iter()
                .filter(|j| j.purpose == Purpose::Build)
                .filter(|j| matches!(j.status, JobStatus::Failed | JobStatus::Rejected))
                .filter(|j| j.role.as_deref() == Some(level))
                // A worker that couldn't run says nothing about the card.
                .filter(|j| !j.error.is_some_and(ErrorCode::should_fail_over))
                .count();
            if tried < TRIES_PER_LEVEL {
                break;
            }
            level = found.escalate_to.as_deref().ok_or_else(|| {
                JobError::State(format!(
                    "card `{card_id}` failed at every level from `{role}`; it needs re-planning"
                ))
            })?;
        }
        let card = self.card(card_id)?;
        let entries = entry_levels(roles);
        // A level that keeps passing this kind of card up is skipped.
        if entries.contains(&level)
            && let Some(up) = roles[level].escalate_to.as_deref()
            && let Some(rate) =
                escalation_rate(&self.store.ledger()?, level, card.kind, ESCALATION_WINDOW)
            && rate > ESCALATION_LIMIT
        {
            let data = json!({"role": level, "kind": card.kind, "rate": rate, "to": up});
            // The log is a record; losing a line must not stop the card.
            let _ = self.log.append(&Record::new("skip_level", data));
            level = up;
        }
        let found = &roles[level];
        if entries.contains(&level) {
            Self::spelled_out(&card, level)?;
        }
        let ready = |cli: &str| {
            cli != self.config.hub
                && self.config.runner(cli).enabled == Some(true)
                && self.runners.contains_key(cli)
                && self.limited_until(cli).is_none()
                && !self.is_unusable(cli)
                && room(cli)
        };
        let options = available_staff(found, ready);
        let (cli, model) = self.choose(level, card_id, &options)?;
        self.delegate_with(
            card_id,
            cli,
            Some(model.to_string()),
            None,
            Purpose::Build,
            Some(level.to_string()),
        )
    }

    fn is_unusable(&self, cli: &str) -> bool {
        let unusable = self.unusable.lock().unwrap_or_else(PoisonError::into_inner);
        unusable.get(cli).is_some_and(|until| *until > now_ms())
    }

    /// After a worker turned out to be signed out or missing: leaves it alone for
    /// a while, and puts a card that was given to a role back in the queue so
    /// that another of the role's staff takes it.
    fn pass_on(&self, job: &Job, code: ErrorCode) {
        if !matches!(code, ErrorCode::AuthRequired | ErrorCode::CliMissing) {
            return;
        }
        self.unusable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(job.cli.clone(), now_ms() + UNUSABLE_MS);
        if job.purpose == Purpose::Build
            && let Some(role) = &job.role
        {
            // If this fails the card is simply a failed one, as reported.
            let _ = self.store.enqueue(&job.card_id, role, now_ms());
        }
    }

    /// Refuses a card that leaves too much to the smallest models: it must name
    /// its files and its checks, and fix an interface or its tests.
    fn spelled_out(card: &TaskCard, level: &str) -> Result<(), JobError> {
        let mut missing = Vec::new();
        if card.files_in_scope.is_empty() {
            missing.push("files_in_scope");
        }
        if card.acceptance.commands.iter().all(|c| c.trim().is_empty()) {
            missing.push("acceptance commands");
        }
        if card.contracts.is_empty() && card.frozen_tests.is_empty() {
            missing.push("contracts or frozen_tests");
        }
        if missing.is_empty() {
            return Ok(());
        }
        Err(JobError::Card(format!(
            "card `{}` isn't specific enough for `{level}`, the lowest level; it is missing {}. \
             Add them, or delegate it to a higher level",
            card.id,
            missing.join(", ")
        )))
    }

    /// Asks `cli` to write the card's tests at `frozen_tests`, before any code
    /// exists. The tests are expected to fail until the feature is built.
    pub fn write_tests(
        self: &Arc<Self>,
        card_id: &str,
        cli: &str,
        model: Option<String>,
    ) -> Result<Job, JobError> {
        if self.card(card_id)?.frozen_tests.is_empty() {
            return Err(JobError::Card(format!(
                "card `{card_id}` has no `frozen_tests`; add the paths its tests go in first"
            )));
        }
        self.delegate_with(card_id, cli, model, None, Purpose::Tests, None)
    }

    /// Tries a card again after an attempt that was rejected or failed, and tells
    /// the worker what went wrong the first time.
    pub fn redelegate(
        self: &Arc<Self>,
        earlier: Ulid,
        cli: &str,
        model: Option<String>,
    ) -> Result<Job, JobError> {
        let job = self.store.get(earlier)?;
        if job.purpose != Purpose::Build
            || !matches!(job.status, JobStatus::Rejected | JobStatus::Failed)
        {
            return Err(JobError::State(format!(
                "only a rejected or failed job can be retried; this one is {}",
                job.status.as_str()
            )));
        }
        let feedback = self.feedback_for(&job);
        self.delegate_with(
            &job.card_id,
            cli,
            model,
            Some(feedback),
            Purpose::Build,
            None,
        )
    }

    /// Gives a card to `cli`, telling it what to know from an earlier try.
    pub fn delegate_told(
        self: &Arc<Self>,
        card_id: &str,
        cli: &str,
        model: Option<String>,
        feedback: Option<String>,
    ) -> Result<Job, JobError> {
        self.delegate_with(card_id, cli, model, feedback, Purpose::Build, None)
    }

    /// The job as it is now, once nothing is still working on it; `None` until
    /// then. A paused job counts as settled.
    pub fn settled(&self, id: Ulid) -> Result<Option<Job>, JobError> {
        let job = self.store.get(id)?;
        let busy = match job.status {
            JobStatus::Queued | JobStatus::Running => true,
            JobStatus::Paused => false,
            _ => self.active().contains_key(&id),
        };
        Ok((!busy).then_some(job))
    }

    /// What went wrong with a job, in words a worker can act on.
    #[must_use]
    pub fn feedback_for(&self, job: &Job) -> String {
        let mut lines = Vec::new();
        lines.extend(
            job.rejected_because
                .iter()
                .map(|why| format!("The founder rejected it: {why}")),
        );
        for review in job.reviews.iter().filter(|r| !r.approve) {
            lines.extend(
                review
                    .reasons
                    .iter()
                    .map(|r| format!("A reviewer said: {r}")),
            );
        }
        let results = fs::read_to_string(self.results_path(job.id).unwrap_or_default())
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<CommandResult>>(&text).ok())
            .unwrap_or_default();
        for result in results.iter().filter(|r| r.exit != Some(0)) {
            let tail = clip(&result.tail, 1_500);
            lines.push(format!("`{}` failed:\n{tail}", result.cmd));
        }
        if lines.is_empty() {
            lines.extend(job.summary.clone());
        }
        lines.join("\n")
    }

    fn delegate_with(
        self: &Arc<Self>,
        card_id: &str,
        cli: &str,
        model: Option<String>,
        feedback: Option<String>,
        purpose: Purpose,
        role: Option<String>,
    ) -> Result<Job, JobError> {
        let card = self.card(card_id)?;
        // Checked again because the card file may have been edited by hand.
        self.allowed(&card)?;
        if let Some(area) = &card.epic
            && crate::breaker::is_paused(self.repo.root(), area).unwrap_or(false)
        {
            return Err(JobError::State(format!(
                "epic `{area}` is paused after repeated failures; look at what went wrong, then \
                 run `pitcrew unpause {area}`"
            )));
        }
        if self.config.charter.autonomy_of(card.kind) == Autonomy::L0 {
            return Err(JobError::Card(format!(
                "cards of kind `{}` are proposals only (L0 in [charter.autonomy]); \
                 the founder does this work or raises the level",
                card.kind.as_str()
            )));
        }
        let runner = self.worker(cli)?;
        if purpose == Purpose::Build && !card.frozen_tests.is_empty() {
            let merged = self
                .store
                .list(&JobFilter {
                    card_id: Some(card.id.clone()),
                    status: Some(JobStatus::Merged),
                })?
                .iter()
                .any(|j| j.purpose == Purpose::Tests);
            if !merged {
                return Err(JobError::State(format!(
                    "card `{}` has frozen tests; write and merge them first (write_tests)",
                    card.id
                )));
            }
        }
        for dependency in &card.depends_on {
            let filter = JobFilter {
                card_id: Some(dependency.clone()),
                status: Some(JobStatus::Merged),
            };
            if self.store.list(&filter)?.iter().all(|j| j.undone.is_some()) {
                return Err(JobError::State(format!(
                    "card `{dependency}` must be merged first"
                )));
            }
        }
        let earlier = self.store.list(&JobFilter {
            card_id: Some(card.id.clone()),
            status: None,
        })?;
        if let Some(busy) = earlier.iter().find(|j| {
            matches!(
                j.status,
                JobStatus::Queued | JobStatus::Running | JobStatus::Paused
            )
        }) {
            return Err(JobError::State(format!(
                "job {} is already working on this card",
                busy.id
            )));
        }
        // Every job that gets its own worktree needs its own number.
        let working = earlier.iter().filter(|j| j.purpose != Purpose::Review);
        let attempt = u32::try_from(working.count())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let mut job = Job::new(card.id.clone(), cli, attempt);
        job.model = model;
        job.feedback = feedback;
        job.purpose = purpose;
        job.role = role;
        if purpose == Purpose::Build {
            job.arm = self.arm_for(&card);
        }
        job.delegated_by = self.hub_client();
        self.store.insert(&job)?;
        self.note(&job, "status", json!({"status": job.status, "cli": cli}))?;

        self.launch(job.clone(), card, runner);
        Ok(job)
    }

    /// Runs a queued or paused job in the background.
    fn launch(self: &Arc<Self>, job: Job, card: TaskCard, runner: Arc<dyn Runner>) {
        let (stop, stopped) = watch::channel(false);
        self.active().insert(job.id, stop);
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let id = job.id;
            if let Err(error) = manager.run(job, card, runner, stopped).await {
                manager.fail(id, &error.to_string());
            }
            manager.active().remove(&id);
        });
    }

    /// Queues cards to go to `role` as soon as each is ready: its dependencies
    /// merged, its epic not paused, and the CLI that would take it with room left
    /// in its usage window. Cards are started by [`tick`](Self::tick), which
    /// [`start_scheduler`](Self::start_scheduler) runs every two seconds.
    pub fn submit(&self, card_ids: &[String], role: &str) -> Result<(), JobError> {
        match self.config.org.get(role) {
            None => return Err(JobError::Runner(format!("no role `{role}` in [org]"))),
            Some(r) if r.kind == RoleKind::Principal => {
                return Err(JobError::Runner(format!(
                    "`{role}` is a principal; principals don't take cards"
                )));
            }
            Some(_) => {}
        }
        // All or nothing: a typo in the last id queues none.
        let cards = card_ids
            .iter()
            .map(|id| self.card(id))
            .collect::<Result<Vec<_>, _>>()?;
        for card in cards {
            self.store.enqueue(&card.id, role, now_ms())?;
        }
        Ok(())
    }

    /// The cards waiting to start, oldest first, with their roles.
    pub fn queued(&self) -> Result<Vec<(String, String)>, JobError> {
        Ok(self.store.queued()?)
    }

    /// Starts every queued card that is ready. Returns how many were started.
    pub fn tick(self: &Arc<Self>) -> Result<usize, JobError> {
        let now = now_ms();
        if self.config.backlog.enabled {
            self.expire_backlog(now)?;
        }
        let mut started = 0;
        let mut running = self.running_per_epic()?;
        for (card, role) in self.fair_order()? {
            let card_id = card.id.clone();
            let area = epic_of(&card);
            let limit = self.config.scheduler.per_epic;
            if limit > 0 && running.get(&area).copied().unwrap_or(0) >= limit {
                continue;
            }
            if !self.dependencies_merged(&card)? {
                continue;
            }
            let tokens = expected_tokens(&self.store.ledger()?, &role, card.difficulty)
                .unwrap_or(DEFAULT_CARD_TOKENS);
            // A card that costs more than u32::MAX tokens is as unaffordable as that.
            let cost = f64::from(u32::try_from(tokens).unwrap_or(u32::MAX));
            let room = |cli: &str| {
                if card.backlog_goal.is_some() {
                    self.backlog_ok(cli, cost, now)
                } else {
                    self.has_room(cli, cost, now)
                }
            };
            match self.delegate_role_if(&card_id, &role, &room) {
                Ok(_) => {
                    self.store.dequeue(&card_id)?;
                    started += 1;
                    *running.entry(area).or_insert(0) += 1;
                }
                // Nothing more can be done at this level: the founder re-plans.
                Err(JobError::State(why)) if why.contains("needs re-planning") => {
                    self.drop_queued(&card_id, &why);
                }
                // Not now: a paused epic, a limit, a full window. Try again later.
                Err(_) => {}
            }
        }
        Ok(started)
    }

    /// How many build jobs are waiting for a slot, running or paused, by epic.
    fn running_per_epic(&self) -> Result<HashMap<String, usize>, JobError> {
        let mut running = HashMap::new();
        for job in self.store.list(&JobFilter::default())? {
            let busy = matches!(
                job.status,
                JobStatus::Queued | JobStatus::Running | JobStatus::Paused
            );
            if busy
                && job.purpose == Purpose::Build
                && let Ok(card) = self.card(&job.card_id)
            {
                *running.entry(epic_of(&card)).or_insert(0) += 1;
            }
        }
        Ok(running)
    }

    /// The queued cards, taking one from each epic in turn (oldest first within
    /// an epic), so one big epic doesn't start all its cards before another
    /// starts any. Cards that can't be read leave the queue.
    fn fair_order(&self) -> Result<Vec<(TaskCard, String)>, JobError> {
        let mut by_epic: Vec<(String, std::collections::VecDeque<(TaskCard, String)>)> = Vec::new();
        for (card_id, role) in self.store.queued()? {
            let Ok(card) = self.card(&card_id) else {
                self.drop_queued(&card_id, "the card can no longer be read");
                continue;
            };
            let area = epic_of(&card);
            match by_epic.iter_mut().find(|(a, _)| *a == area) {
                Some((_, list)) => list.push_back((card, role)),
                None => by_epic.push((area, std::collections::VecDeque::from([(card, role)]))),
            }
        }
        let mut order = Vec::new();
        loop {
            let mut took = false;
            for (_, list) in &mut by_epic {
                if let Some(next) = list.pop_front() {
                    order.push(next);
                    took = true;
                }
            }
            if !took {
                return Ok(order);
            }
        }
    }

    /// The longest a `job_wait` call blocks, in seconds.
    #[must_use]
    pub fn wait_cap_s(&self) -> u64 {
        self.config.mcp.wait_s
    }

    /// Notes that the hub is in use, so background work waits.
    pub fn hub_called(&self) {
        self.hub_seen_ms.store(now_ms(), Ordering::Relaxed);
    }

    /// Whether background work may start on `cli` now.
    fn backlog_ok(&self, cli: &str, cost: f64, now: u64) -> bool {
        let backlog = &self.config.backlog;
        let window = self.store.get_window(cli).ok().flatten().map(|mut w| {
            w.roll(now);
            w
        });
        let day_ago = now.saturating_sub(86_400_000);
        let is_backlog = |id: &str| self.card(id).is_ok_and(|c| c.backlog_goal.is_some());
        let tokens_today = self
            .store
            .ledger()
            .unwrap_or_default()
            .iter()
            .filter(|e| e.cli == cli && e.ended_ms >= day_ago && is_backlog(&e.card_id))
            .filter_map(LedgerEntry::tokens)
            .sum();
        let jobs = self.store.list(&JobFilter::default()).unwrap_or_default();
        let unreviewed = crate::inbox::waiting(&jobs)
            .iter()
            .filter(|j| is_backlog(&j.card_id))
            .count();
        let facts = Facts {
            quiet_ms: now.saturating_sub(self.hub_seen_ms.load(Ordering::Relaxed)),
            resets_in_ms: window.as_ref().map(|w| w.ends_ms().saturating_sub(now)),
            has_room: window
                .as_ref()
                .is_none_or(|w| w.may_start(cost, WINDOW_MARGIN, backlog.reserve)),
            tokens_today,
            unreviewed,
        };
        backlog_may_start(backlog, cli, &facts).is_ok()
    }

    /// Queues a background card for `role`. Refused unless background work is
    /// on, the card is low-risk tests, docs or refactoring work, and it names
    /// one of the goals in `[backlog]`.
    pub fn backlog_add(&self, card: &TaskCard, role: &str) -> Result<(), JobError> {
        let backlog = &self.config.backlog;
        if !backlog.enabled {
            return Err(JobError::State(
                "background work is off; set `[backlog] enabled = true` to allow it".into(),
            ));
        }
        if !matches!(
            card.kind,
            CardKind::Tests | CardKind::Docs | CardKind::Refactor
        ) {
            return Err(JobError::Card(
                "background cards must be of kind tests, docs or refactor".into(),
            ));
        }
        if card.risk != Risk::Low {
            return Err(JobError::Card("background cards must be low risk".into()));
        }
        match card.backlog_goal {
            Some(goal) if goal < backlog.goals.len() => {}
            _ => {
                return Err(JobError::Card(
                    "a background card must set `backlog_goal` to a position in `[backlog] goals`"
                        .into(),
                ));
            }
        }
        self.create_card(card)?;
        self.submit(std::slice::from_ref(&card.id), role)
    }

    /// Drops background changes nobody looked at for `stale_days`. Their
    /// worktrees go with the next `pitcrew gc`.
    fn expire_backlog(&self, now: u64) -> Result<(), JobError> {
        let cutoff = now.saturating_sub(self.config.backlog.stale_days.saturating_mul(86_400_000));
        let filter = JobFilter {
            card_id: None,
            status: Some(JobStatus::Succeeded),
        };
        for job in self.store.list(&filter)? {
            let old = job.ended_ms.is_some_and(|t| t < cutoff);
            let background = self
                .card(&job.card_id)
                .is_ok_and(|c| c.backlog_goal.is_some());
            if old && background && job.purpose == Purpose::Build {
                let job = self
                    .store
                    .update(job.id, |j| j.status = JobStatus::Rejected)?;
                self.note(&job, "backlog_stale", json!({"card": job.card_id}))?;
            }
        }
        Ok(())
    }

    /// Whether `cli` has room in its usage window for `cost` more tokens.
    fn has_room(&self, cli: &str, cost: f64, now: u64) -> bool {
        let Ok(Some(mut window)) = self.store.get_window(cli) else {
            return true;
        };
        window.roll(now);
        window.may_start(cost, WINDOW_MARGIN, 0.0)
    }

    /// Whether every card `card` depends on has a merged job.
    fn dependencies_merged(&self, card: &TaskCard) -> Result<bool, JobError> {
        for dependency in &card.depends_on {
            let merged = self
                .store
                .list(&JobFilter {
                    card_id: Some(dependency.clone()),
                    status: Some(JobStatus::Merged),
                })?
                .iter()
                .any(|j| j.purpose == Purpose::Build && j.undone.is_none());
            if !merged {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Takes a card off the queue and records why, for the digest.
    fn drop_queued(&self, card_id: &str, why: &str) {
        let _ = self.store.dequeue(card_id);
        let _ = self.log.append(&Record::new(
            "unqueued",
            json!({"card": card_id, "why": why}),
        ));
    }

    /// Runs [`tick`](Self::tick) every two seconds until the manager is dropped.
    /// Call once per process.
    pub fn start_scheduler(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SCHEDULER_PERIOD).await;
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                // A failed tick is tried again at the next one.
                let _ = manager.tick();
            }
        });
    }

    /// Shows, every few seconds, that a job is still running. A job that stops
    /// doing so belongs to a pitcrew that was killed or crashed.
    fn heartbeat(self: &Arc<Self>, id: Ulid) -> Beat {
        let weak = Arc::downgrade(self);
        Beat(tokio::spawn(async move {
            loop {
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                // A failed write is tried again at the next beat.
                let _ = manager.store.update(id, |j| {
                    if j.status == JobStatus::Running {
                        j.heartbeat_ms = now_ms();
                    }
                });
                drop(manager);
                tokio::time::sleep(HEARTBEAT_PERIOD).await;
            }
        }))
    }

    /// Whether a job that no running worker owns has been silent long enough to
    /// belong to a pitcrew that has stopped.
    fn orphaned(&self, job: &Job) -> bool {
        let seen = job.heartbeat_ms.max(job.created_ms);
        !self.active().contains_key(&job.id) && now_ms().saturating_sub(seen) >= ORPHAN_AFTER_MS
    }

    /// Jobs that were running when pitcrew stopped become paused, with their
    /// work so far saved on their branch, so that they continue where they were
    /// instead of staying "running" for ever.
    fn recover(&self) -> Result<(), JobError> {
        let running = JobFilter {
            card_id: None,
            status: Some(JobStatus::Running),
        };
        for job in self.store.list(&running)? {
            if !self.orphaned(&job) {
                continue;
            }
            if let Some(wt) = self.worktree_of(&job) {
                // Whatever the worker left is kept; there may be nothing.
                let _ = self.repo.commit_all(
                    &wt,
                    &format!("pitcrew: checkpoint after a stop ({})", job.card_id),
                );
            }
            let job = self.store.update(job.id, |j| {
                j.status = JobStatus::Paused;
                j.resume_at_ms = Some(now_ms());
            })?;
            self.note(&job, "recovered", json!({"was": "running"}))?;
        }
        Ok(())
    }

    /// Picks up jobs an earlier pitcrew left paused, or left running or queued
    /// when it stopped. Each continues on the CLI it began on, in its own
    /// session when the CLI gave one. Call once, from a process that stays
    /// running. Returns how many were picked up.
    pub fn resume_paused(self: &Arc<Self>) -> Result<usize, JobError> {
        self.recover()?;
        let mut jobs = self.store.list(&JobFilter {
            card_id: None,
            status: Some(JobStatus::Paused),
        })?;
        let queued = self.store.list(&JobFilter {
            card_id: None,
            status: Some(JobStatus::Queued),
        })?;
        jobs.extend(queued.into_iter().filter(|j| self.orphaned(j)));
        let mut count = 0;
        for job in jobs {
            if self.active().contains_key(&job.id) {
                continue;
            }
            let (Ok(card), Some(runner)) = (self.card(&job.card_id), self.runners.get(&job.cli))
            else {
                continue;
            };
            if let Some(until) = job.resume_at_ms {
                self.limit(&job.cli, until);
            }
            self.launch(job, card, runner.clone());
            count += 1;
        }
        Ok(count)
    }

    /// Notes that a worker can't be used until `until_ms`.
    fn limit(&self, cli: &str, until_ms: u64) {
        let mut limited = self.limited.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = limited.entry(cli.to_string()).or_default();
        *entry = (*entry).max(until_ms);
    }

    /// When `cli` may be used again, if it is at a limit now.
    fn limited_until(&self, cli: &str) -> Option<u64> {
        let limited = self.limited.lock().unwrap_or_else(PoisonError::into_inner);
        limited.get(cli).copied().filter(|until| *until > now_ms())
    }

    fn active(&self) -> std::sync::MutexGuard<'_, HashMap<Ulid, watch::Sender<bool>>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, job: &Job, kind: &str, data: Value) -> Result<(), JobError> {
        self.log
            .append(&Record::new(kind, data).for_job(job.id, job.card_id.clone()))?;
        if kind == "status" {
            self.refresh_board();
            let event = match job.status {
                JobStatus::Succeeded if job.purpose == Purpose::Build => {
                    Some(if job.risk == Some(Risk::High) {
                        "review"
                    } else {
                        "done"
                    })
                }
                JobStatus::Failed => Some("failed"),
                JobStatus::Paused => Some("paused"),
                JobStatus::Merged => Some("merged"),
                _ => None,
            };
            if let Some(event) = event {
                self.notify(event, job);
            }
        } else if kind == "recovered" {
            self.notify("recovered", job);
        }
        Ok(())
    }

    /// Runs the user's notification program, if one is set for this event. It
    /// runs without a shell, in the background, and is stopped after ten
    /// seconds. A failure to notify never changes what happens to the job.
    fn notify(&self, event: &str, job: &Job) {
        let Some(argv) = self
            .config
            .notify
            .command
            .as_ref()
            .filter(|a| !a.is_empty())
        else {
            return;
        };
        if !self.config.notify.on.iter().any(|e| e == event) {
            return;
        }
        let Some(program) = find_program(&argv[0], self.repo.root()) else {
            return;
        };
        let message = match event {
            "review" => format!(
                "{} by {} is waiting for you (high risk)",
                job.card_id, job.cli
            ),
            "done" => format!("{} by {} finished", job.card_id, job.cli),
            "failed" => format!("{} by {} failed", job.card_id, job.cli),
            "paused" => format!("{} by {} paused at a usage limit", job.card_id, job.cli),
            "recovered" => format!("{} by {} continues after a stop", job.card_id, job.cli),
            _ => format!("{} by {} was merged", job.card_id, job.cli),
        };
        let mut command = std::process::Command::new(program);
        command
            .args(argv.iter().skip(1))
            .current_dir(self.repo.root())
            .env("PITCREW_EVENT", event)
            .env("PITCREW_MESSAGE", format!("pitcrew: {message}"))
            .env("PITCREW_JOB", job.id.to_string())
            .env("PITCREW_CARD", &job.card_id)
            .env("PITCREW_CLI", &job.cli)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        for (name, _) in std::env::vars_os() {
            if pitcrew_runners::process::looks_secret(&name.to_string_lossy()) {
                command.env_remove(name);
            }
        }
        let Ok(mut child) = command.spawn() else {
            return;
        };
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }

    /// Rewrites the work board from the jobs as they stand: the latest job on each
    /// card. The board is a convenience for the workers; a failure to write it
    /// never matters to the job.
    fn refresh_board(&self) {
        let Ok(jobs) = self.store.list(&JobFilter::default()) else {
            return;
        };
        let mut latest: BTreeMap<&str, &Job> = BTreeMap::new();
        for job in jobs.iter().filter(|j| j.purpose != Purpose::Review) {
            latest.insert(&job.card_id, job);
        }
        let entries: Vec<BoardEntry> = latest
            .values()
            .map(|job| BoardEntry {
                card_id: job.card_id.clone(),
                title: self.card(&job.card_id).map(|c| c.title).unwrap_or_default(),
                cli: job.cli.clone(),
                status: job.status.as_str().to_string(),
                job_id: job.id.to_string(),
            })
            .collect();
        let _ = write_board(&self.brain(), &entries);
    }

    /// Keeps what worked for this kind of card, for the hints in later bundles.
    fn remember(&self, job: &Job) {
        let Ok(card) = self.card(&job.card_id) else {
            return;
        };
        let tokens = job
            .usage
            .input_tokens
            .map(|i| i.saturating_add(job.usage.output_tokens.unwrap_or(0)));
        let recipe = pitcrew_brain::recipes::Recipe {
            cli: job.cli.clone(),
            model: job.model.clone(),
            role: job.role.clone(),
            difficulty: format!("{:?}", card.difficulty).to_ascii_lowercase(),
            tokens,
            files_in_scope: card.files_in_scope.clone(),
        };
        let _ = pitcrew_brain::recipes::record(&self.brain(), card.kind.as_str(), &recipe);
    }

    /// Saves what a merged job did, for the cards that depend on it.
    fn summarise(&self, job: &Job, files: &[String]) {
        let title = self.card(&job.card_id).map(|c| c.title).unwrap_or_default();
        let mut text = format!(
            "# {} ({})\n\nDone by `{}` on attempt {}.\n",
            title, job.card_id, job.cli, job.attempt
        );
        if !files.is_empty() {
            text.push_str("\nFiles changed:\n");
            for file in files {
                let _ = writeln!(text, "- {file}");
            }
        }
        if let Some(summary) = &job.summary {
            let _ = write!(text, "\nWhat the worker said:\n\n{summary}\n");
        }
        let _ = write_summary(&self.brain(), &job.card_id, &text);
    }

    /// Ends a job after an error inside pitcrew itself.
    fn fail(&self, id: Ulid, message: &str) {
        let updated = self.store.update(id, |j| {
            if j.status.can_become(JobStatus::Failed) {
                j.status = JobStatus::Failed;
                j.summary = Some(message.to_string());
                j.ended_ms = Some(now_ms());
            }
        });
        // If even this fails there is nowhere left to report it but the log.
        let _ = updated.map(|job| {
            self.account(&job);
            self.note(
                &job,
                "status",
                json!({"status": job.status, "error": message}),
            )
        });
    }

    fn finish(&self, id: Ulid, change: impl FnOnce(&mut Job)) -> Result<(), JobError> {
        let job = self.store.update(id, |j| {
            change(j);
            j.ended_ms = Some(now_ms());
        })?;
        self.account(&job);
        self.note(
            &job,
            "status",
            json!({"status": job.status, "usage": job.usage}),
        )
    }

    /// Writes the job's ledger entry. A ledger problem is logged, never allowed
    /// to change how the job ended.
    fn account(&self, job: &Job) {
        let card = self.card(&job.card_id).ok();
        let entry = LedgerEntry {
            job_id: job.id,
            card_id: job.card_id.clone(),
            cli: job.cli.clone(),
            model: job.model.clone(),
            difficulty: card.as_ref().map(|c| c.difficulty),
            risk: card.as_ref().map(|c| c.risk),
            attempt: job.attempt,
            status: job.status,
            error: job.error,
            usage: job.usage.clone(),
            checked: self.results_path(job.id).is_ok_and(|p| p.exists()),
            ended_ms: job.ended_ms.unwrap_or_else(now_ms),
            pauses: job.pauses,
            kind: card.as_ref().map(|c| c.kind),
            role: job.role.clone(),
            purpose: job.purpose,
            started_ms: job.started_ms,
            meter_before: job.meter_before,
            meter_after: job.meter_after,
            arm: job.arm.clone(),
            exploration: job.exploration,
            warm: job.warm,
        };
        let written = self
            .store
            .record_attempt(&entry)
            .map_err(JobError::from)
            .and_then(|()| {
                let data = serde_json::to_value(&entry).map_err(StoreError::Json)?;
                self.note(job, "ledger", data)
            });
        if let Err(error) = written {
            // Nothing more can be done if the log fails too.
            let _ = self.note(job, "ledger_error", json!({"error": error.to_string()}));
        }
    }

    async fn run(
        self: &Arc<Self>,
        mut job: Job,
        card: TaskCard,
        runner: Arc<dyn Runner>,
        mut cancelled: watch::Receiver<bool>,
    ) -> Result<(), JobError> {
        let key = self.session_key(&job, &card);
        let mut used = (0, 0);
        if let Some(session) = key.as_ref().and_then(|k| self.take_session(k)) {
            used = (session.cards, session.tokens);
            job = self.store.update(job.id, |j| {
                j.session_id = Some(session.id);
                j.session_usage = session.total;
                j.warm = true;
            })?;
        }
        let stopped = |j: &mut Job| j.status = JobStatus::Cancelled;
        let mut worktree = None;
        let (outcome, worktree) = loop {
            let Some(_permit) = self.turn(&job.cli, &mut cancelled).await? else {
                return self.finish(job.id, stopped);
            };
            let worktree = match worktree.take() {
                Some(existing) => existing,
                None => match self.worktree_of(&job) {
                    Some(existing) => existing,
                    None => self.checkout(&card, job.attempt)?,
                },
            };
            let slot = self.take_slot(&job.cli);
            let Some(claimed) = self.claim(job.id, slot.n, &worktree)? else {
                return Ok(());
            };
            job = claimed;

            let _beat = self.heartbeat(job.id);
            let started = Instant::now();
            // Only the first run of a job: the change since then is the job's.
            if job.meter_before.is_none() {
                let before = runner.meter().await;
                job = self.store.update(job.id, |j| j.meter_before = before)?;
            }
            let mut outcome = self
                .work(&job, &card, &worktree, runner.clone(), &mut cancelled)
                .await?;
            // The session of an earlier card couldn't be continued. That is no fault
            // of this card, so it starts afresh.
            if job.warm
                && job.pauses == 0
                && matches!(
                    outcome.error,
                    Some((ErrorCode::CliError | ErrorCode::ParseError, _))
                )
                && !*cancelled.borrow()
            {
                used = (0, 0);
                job = self.start_cold(&job, &outcome)?;
                continue;
            }
            if runner.counts_whole_session() {
                job = self.own_usage(&job, &mut outcome)?;
            }
            self.count_usage(&job, &outcome);
            // Our own clock, when the CLI doesn't say how long it took.
            let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            outcome.usage.duration_ms.get_or_insert(elapsed);
            let mut usage = job.usage.clone();
            usage.add(&outcome.usage);
            outcome.usage = usage;
            if outcome.session_id.is_none() {
                outcome.session_id.clone_from(&job.session_id);
            }

            job = self.meter_reading(job, &outcome)?;

            let at_limit = matches!(
                outcome.error,
                Some((ErrorCode::RateLimited | ErrorCode::QuotaExhausted, _))
            );
            if !at_limit || job.pauses >= MAX_PAUSES || *cancelled.borrow() {
                break (outcome, worktree);
            }
            job = self.pause(&job, &card, &worktree, outcome)?;
        };
        let after = runner.meter().await;
        let exploration = self.exploration(job.id, &card, &worktree.path);
        let job = self.store.update(job.id, |j| {
            // A CLI that only reports during a run gets this from the next one.
            j.meter_after = after.or(j.meter_after);
            j.exploration = exploration;
        })?;
        let session = outcome.session_id.clone().map(|id| {
            let taken =
                outcome.usage.input_tokens.unwrap_or(0) + outcome.usage.output_tokens.unwrap_or(0);
            Session {
                id,
                total: job.session_usage.clone(),
                cards: used.0 + 1,
                tokens: used.1 + taken,
            }
        });
        self.conclude(&job, &card, &worktree, outcome, cancelled)
            .await?;
        // Only a session whose card passed is worth continuing.
        if let Some((key, session)) = key.zip(session)
            && matches!(
                self.store.get(job.id)?.status,
                JobStatus::Succeeded | JobStatus::Merged
            )
        {
            self.keep_session(key, session);
        }
        Ok(())
    }

    /// Marks a waiting job as running. `None` if another pitcrew has already
    /// picked up the same paused job.
    fn claim(&self, id: Ulid, slot: u32, worktree: &Worktree) -> Result<Option<Job>, JobError> {
        let mut claimed = true;
        let job = self.store.update(id, |j| {
            claimed = matches!(j.status, JobStatus::Queued | JobStatus::Paused);
            if claimed {
                j.status = JobStatus::Running;
                // Kept over a pause, as the meter reading before it is.
                j.started_ms.get_or_insert_with(now_ms);
                j.slot = Some(slot);
                j.resume_at_ms = None;
                j.worktree = Some(worktree.path.clone());
                j.branch = Some(worktree.branch.clone());
            }
        })?;
        Ok(claimed.then_some(job))
    }

    /// Puts a job whose warm session couldn't be continued back to start afresh.
    fn start_cold(&self, job: &Job, outcome: &Outcome) -> Result<Job, JobError> {
        let job = self.store.update(job.id, |j| {
            j.status = JobStatus::Queued;
            j.session_id = None;
            j.session_usage = Usage::default();
            j.warm = false;
        })?;
        self.note(&job, "warm_failed", json!({"error": outcome.error}))?;
        Ok(job)
    }

    /// Reduces a whole session's usage to this run's part of it.
    fn own_usage(&self, job: &Job, outcome: &mut Outcome) -> Result<Job, JobError> {
        let total = outcome.usage.clone();
        if job.session_id.is_some() {
            outcome.usage = total.since(&job.session_usage);
        }
        Ok(self.store.update(job.id, |j| j.session_usage = total)?)
    }

    /// The warm session this job could continue or leave behind. None unless
    /// `[brain] warm_sessions` is on and the card belongs to an epic.
    fn session_key(&self, job: &Job, card: &TaskCard) -> Option<SessionKey> {
        let fresh = job.purpose == Purpose::Build
            && job.attempt == 1
            && job.pauses == 0
            && job.session_id.is_none();
        let control = job.arm.as_deref().is_some_and(|a| a.contains(":control:"));
        (self.config.brain.warm_sessions && fresh && !control)
            .then(|| card.epic.clone())
            .flatten()
            .map(|epic| (job.cli.clone(), job.model.clone(), job.role.clone(), epic))
    }

    /// Takes a free session, unless starting cold is known to cost too little to
    /// be worth avoiding.
    fn take_session(&self, key: &SessionKey) -> Option<Session> {
        let startup = crate::calibrate_cmd::load(self.repo.root())
            .into_iter()
            .find(|o| o.cli == key.0 && o.model == key.1);
        if startup.is_some_and(|o| !prefer_warm(o.tokens, DEFAULT_CARD_TOKENS)) {
            return None;
        }
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.remove(key)
    }

    /// Keeps a session for the next card, unless it is due to be retired.
    fn keep_session(&self, key: SessionKey, session: Session) {
        let brain = &self.config.brain;
        if session.cards >= brain.max_cards_per_session
            || session.tokens >= brain.max_session_tokens
        {
            return;
        }
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.insert(key, session);
    }

    /// Which group of the running experiment the card falls in, if it is one
    /// that may be experimented on: low or medium risk and not background work.
    /// Only the first experiment still collecting takes cards.
    fn arm_for(&self, card: &TaskCard) -> Option<String> {
        if card.risk == Risk::High || card.backlog_goal.is_some() {
            return None;
        }
        let root = self.repo.root();
        let entries = self.store.ledger().ok()?;
        let open = crate::experiment_cmd::all(root).into_iter().find(|e| {
            !e.edited
                && decide(&pairs(&entries, &e.id, e.experiment.metric), &e.experiment)
                    == Verdict::Collecting
        })?;
        // Without the lock the file could be rewritten to suit the results.
        crate::experiment_cmd::lock(root, &open.id).ok()?;
        let control = in_control(&open.id, &card.id, open.experiment.control_share);
        Some(label(&open.id, control, card.files_in_scope.len()))
    }

    /// Files read that the card didn't name or suggest, per file it did. `None`
    /// when the CLI reported no file reads.
    fn exploration(&self, id: Ulid, card: &TaskCard, root: &Path) -> Option<f64> {
        let read = ExplorationMap::load(&self.map_path(id)).files_read(root);
        if read.is_empty() {
            return None;
        }
        let mut given: BTreeSet<String> = card.files_in_scope.iter().cloned().collect();
        given.extend(pitcrew_brain::learned::suggest(
            &self.brain(),
            &card.files_in_scope,
        ));
        let outside = read.difference(&given).count();
        #[allow(clippy::cast_precision_loss)]
        Some(outside as f64 / given.len().max(1) as f64)
    }

    /// Remembers the files a merged job needed beyond those its card named.
    fn learn(&self, job: &Job, changed: &[String]) {
        let (Ok(card), Some(root)) = (self.card(&job.card_id), &job.worktree) else {
            return;
        };
        let map = ExplorationMap::load(&self.map_path(job.id));
        let mut needed = map.read_before_writing(root);
        needed.extend(
            map.files_read(root)
                .into_iter()
                .filter(|f| changed.contains(f)),
        );
        let needed: Vec<String> = needed.into_iter().collect();
        // A lost lesson is not a failure of the merge.
        let _ = pitcrew_brain::learned::record(&self.brain(), &card.files_in_scope, &needed);
    }

    /// Takes the meter reading a CLI sent during a run. It comes before the run's
    /// work is counted, so it is where this job starts and where the job before it
    /// on the same CLI ended.
    fn meter_reading(&self, job: Job, outcome: &Outcome) -> Result<Job, JobError> {
        let Some(reading) = outcome.meter else {
            return Ok(job);
        };
        let earlier = {
            let mut last = self.metered.lock().unwrap_or_else(PoisonError::into_inner);
            last.insert(job.cli.clone(), job.id)
        };
        if let Some(id) = earlier.filter(|id| *id != job.id) {
            let done = self.store.update(id, |j| j.meter_after = Some(reading))?;
            if done.ended_ms.is_some() {
                self.account(&done);
            }
        }
        Ok(self.store.update(job.id, |j| {
            j.meter_before.get_or_insert(reading);
        })?)
    }

    /// Adds one run to its CLI's usage window, and notes a limit if it hit one.
    /// A failure to keep the window is not a failure of the job.
    fn count_usage(&self, job: &Job, outcome: &Outcome) {
        let now = now_ms();
        let weight = job
            .model
            .as_ref()
            .and_then(|m| self.config.usage.weights.get(&format!("{}:{m}", job.cli)))
            .copied()
            .unwrap_or(1.0);
        let _guard = self.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let length = self.config.usage.window_hours.saturating_mul(3_600_000);
        let loaded = self.store.get_window(&job.cli).ok().flatten();
        let mut window = loaded.unwrap_or_else(|| Window::new(&job.cli, length, now));
        window.length_ms = length;
        window.record(weigh(&outcome.usage, weight), now);
        if matches!(
            outcome.error,
            Some((ErrorCode::RateLimited | ErrorCode::QuotaExhausted, _))
        ) {
            window.limit_hit(now, outcome.resets_at_ms);
        }
        let _ = self.store.put_window(&window);
    }

    /// The staff entry to use among those that can take work: the first, or with
    /// `[routing] learned` the one picked by how each has done at this role.
    fn choose<'a>(
        &self,
        level: &str,
        card_id: &str,
        options: &[(&'a str, &'a str)],
    ) -> Result<(&'a str, &'a str), JobError> {
        let none = || JobError::Runner(format!("no staff of `{level}` can take work right now"));
        let first = *options.first().ok_or_else(none)?;
        if !self.config.routing.learned || options.len() < 2 {
            return Ok(first);
        }
        let ledger = self.store.ledger()?;
        let arms: Vec<Arm> = options
            .iter()
            .map(|(cli, model)| {
                let r = staff_record(&ledger, level, cli, model);
                Arm {
                    staff: format!("{cli}:{model}"),
                    passes: r.passes,
                    fails: r.fails,
                    median_tokens: r
                        .median_tokens
                        .map_or(1.0, |t| f64::from(u32::try_from(t).unwrap_or(u32::MAX))),
                }
            })
            .collect();
        // Different cards and different moments draw differently.
        let seed = card_id.bytes().fold(now_ms(), |acc, b| {
            acc.wrapping_mul(31).wrapping_add(u64::from(b))
        });
        let picked = pick(&arms, seed)
            .and_then(|i| options.get(i).copied())
            .unwrap_or(first);
        let among: Vec<&str> = arms.iter().map(|a| a.staff.as_str()).collect();
        let data = json!({"role": level, "card": card_id, "picked": format!("{}:{}", picked.0, picked.1), "among": among});
        // The log is a record; losing a line must not stop the card.
        let _ = self.log.append(&Record::new("learned_pick", data));
        Ok(picked)
    }

    /// Whether the card gets a worktree with only the folders it needs.
    fn is_sparse(&self, card: &TaskCard) -> bool {
        let most = self.config.brain.sparse_max_files;
        most > 0 && !card.files_in_scope.is_empty() && card.files_in_scope.len() <= most
    }

    /// A new worktree for an attempt at `card`: sparse when the card is small
    /// enough, else whole.
    fn checkout(&self, card: &TaskCard, attempt: u32) -> Result<Worktree, JobError> {
        let wt = if self.is_sparse(card) {
            let paths: Vec<String> = card
                .files_in_scope
                .iter()
                .chain(&card.do_not_change)
                .chain(&card.frozen_tests)
                .cloned()
                .collect();
            match self.repo.create_sparse(&card.id, attempt, &paths) {
                // A path git can't use: give the worker the whole project instead.
                Err(GitError::BadPath(_)) => self.repo.create(&card.id, attempt)?,
                other => other?,
            }
        } else {
            self.repo.create(&card.id, attempt)?
        };
        let report =
            pitcrew_brain::skills::sync(&wt.path, &self.brain(), &self.config.skills.targets);
        let patterns: Vec<String> = report
            .written
            .iter()
            .map(|p| format!("/{}/", p.trim_matches('/')))
            .collect();
        let _ = self.repo.exclude(&patterns);
        Ok(wt)
    }

    /// Waits for a free slot on `cli`, and for any usage limit on it to reset.
    /// `None` if the job was cancelled while waiting.
    async fn turn(
        &self,
        cli: &str,
        cancelled: &mut watch::Receiver<bool>,
    ) -> Result<Option<OwnedSemaphorePermit>, JobError> {
        let slot = self
            .slots
            .get(cli)
            .cloned()
            .ok_or_else(|| JobError::Runner(format!("no slot for `{cli}`")))?;
        loop {
            // `pitcrew pause` stops new work; running jobs carry on.
            if self.repo.root().join(PAUSE_FILE).exists() {
                tokio::select! {
                    () = tokio::time::sleep(PAUSE_CHECK) => continue,
                    Ok(_) = cancelled.wait_for(|c| *c) => return Ok(None),
                }
            }
            if let Some(until) = self.limited_until(cli) {
                let wait = Duration::from_millis(until.saturating_sub(now_ms()));
                tokio::select! {
                    () = tokio::time::sleep(wait) => continue,
                    Ok(_) = cancelled.wait_for(|c| *c) => return Ok(None),
                }
            }
            let permit = tokio::select! {
                permit = slot.clone().acquire_owned() =>
                    permit.map_err(|e| JobError::State(e.to_string()))?,
                Ok(_) = cancelled.wait_for(|c| *c) => return Ok(None),
            };
            // The limit may have been hit while this job waited for a slot.
            if self.limited_until(cli).is_none() {
                return Ok(Some(permit));
            }
        }
    }

    /// Saves the work so far and marks the job to continue after the limit.
    fn pause(
        &self,
        job: &Job,
        card: &TaskCard,
        worktree: &Worktree,
        outcome: Outcome,
    ) -> Result<Job, JobError> {
        let until = outcome
            .resets_at_ms
            .unwrap_or_else(|| now_ms().saturating_add(DEFAULT_PAUSE_MS));
        self.repo.commit_all(
            worktree,
            &format!("pitcrew: checkpoint {} ({})", card.title, card.id),
        )?;
        self.limit(&job.cli, until);
        let job = self.store.update(job.id, |j| {
            j.status = JobStatus::Paused;
            j.resume_at_ms = Some(until);
            j.pauses += 1;
            j.session_id = outcome.session_id;
            j.usage = outcome.usage;
        })?;
        self.note(
            &job,
            "status",
            json!({"status": job.status, "resume_at_ms": until}),
        )?;
        Ok(job)
    }

    /// Runs the worker on the card, logging everything it reports.
    async fn work(
        &self,
        job: &Job,
        card: &TaskCard,
        worktree: &Worktree,
        runner: Arc<dyn Runner>,
        cancelled: &mut watch::Receiver<bool>,
    ) -> Result<Outcome, JobError> {
        // With a session to resume, the worker already knows the task.
        let reviewing = job.purpose == Purpose::Review;
        let prompt = if reviewing {
            self.review_prompt(card, &self.repo.diff(worktree, None)?)
        } else {
            match (job.pauses, &job.session_id) {
                (0, _) if job.warm => format!("{NEW_FOLDER}{}", self.build_prompt(job, card)),
                (0, _) => self.build_prompt(job, card),
                (_, Some(_)) => CONTINUE.to_string(),
                (_, None) => format!("{}\n{CONTINUE}", self.build_prompt(job, card)),
            }
        };
        self.note(job, "prompt", self.redact(json!({"text": prompt})))?;
        let request = RunRequest {
            prompt,
            cwd: worktree.path.clone(),
            model: job.model.clone(),
            permission: match self.config.permissions.default {
                _ if reviewing => Permission::ReadOnly,
                Permission::Full if !self.config.permissions.allow_full => Permission::Edit,
                other => other,
            },
            resume: job.session_id.clone(),
            timeout: Duration::from_secs(
                60 * u64::from(self.config.runner(&job.cli).timeout_minutes),
            ),
            commands: if reviewing {
                Vec::new()
            } else {
                self.checking_commands(card)
            },
        };
        let (events, mut received) = mpsc::channel::<Event>(64);
        let handle = match runner.start(request, events).await {
            Ok(handle) => handle,
            Err(e) => {
                return Ok(Outcome {
                    error: Some((e.code, e.message)),
                    ..Outcome::default()
                });
            }
        };
        let stop = handle.canceller();
        // A redacted project keeps no record of what tools were given.
        let map_path = self.map_path(job.id);
        let mut map = ExplorationMap::load(&map_path);
        let mut listening = true;
        while listening {
            tokio::select! {
                event = received.recv() => match event {
                    Some(event) => {
                        if !self.config.logs.redact {
                            map.record(&event);
                        }
                        let data = serde_json::to_value(&event).map_err(StoreError::Json)?;
                        self.note(job, "event", self.redact(data))?;
                    }
                    None => listening = false,
                },
                Ok(_) = cancelled.wait_for(|c| *c) => {
                    stop.cancel();
                    listening = false;
                }
            }
        }
        // Keep draining so the runner is never blocked on a full channel.
        tokio::spawn(async move { while received.recv().await.is_some() {} });
        let outcome = handle.wait().await;
        map.save(&map_path)?;
        Ok(outcome)
    }

    /// Where a job's exploration map is kept.
    fn map_path(&self, id: Ulid) -> PathBuf {
        self.brain()
            .join("jobs")
            .join(id.to_string())
            .join("map.json")
    }

    /// Records a run that ended in an error of the CLI's.
    fn conclude_failed(
        &self,
        job: &Job,
        code: ErrorCode,
        outcome: Outcome,
    ) -> Result<(), JobError> {
        let message = outcome
            .error
            .map(|(_, message)| message)
            .unwrap_or_default();
        self.finish(job.id, |j| {
            j.status = if code == ErrorCode::Cancelled {
                JobStatus::Cancelled
            } else {
                JobStatus::Failed
            };
            j.error = Some(code);
            j.session_id = outcome.session_id;
            j.usage = outcome.usage;
            j.summary = Some(clip(&message, SUMMARY_CHARS));
        })?;
        self.pass_on(job, code);
        Ok(())
    }

    /// Commits the change, runs the card's commands and records the verdict.
    async fn conclude(
        &self,
        job: &Job,
        card: &TaskCard,
        worktree: &Worktree,
        outcome: Outcome,
        cancelled: watch::Receiver<bool>,
    ) -> Result<(), JobError> {
        if let Some((code, _)) = outcome.error {
            return self.conclude_failed(job, code, outcome);
        }

        self.repo
            .commit_all(worktree, &format!("pitcrew: {} ({})", card.title, card.id))?;
        // Rated before any command runs, from what the worker changed.
        let changes: Vec<Change> = self
            .repo
            .changes(worktree)?
            .into_iter()
            .map(|(path, deleted)| Change { path, deleted })
            .collect();
        let touched: Vec<&str> = changes
            .iter()
            .map(|c| c.path.as_str())
            .filter(|path| card.do_not_change.iter().any(|e| is_within(path, e)))
            .collect();
        let tests = job.purpose == Purpose::Tests;
        let forbidden = if tests {
            tests_problem(card, &changes)
        } else {
            let frozen: Vec<&str> = changes
                .iter()
                .map(|c| c.path.as_str())
                .filter(|path| card.frozen_tests.iter().any(|e| is_within(path, e)))
                .collect();
            let mut problems = Vec::new();
            if !touched.is_empty() {
                problems.push(format!(
                    "changed files the card says not to change: {}",
                    touched.join(", ")
                ));
            }
            if !frozen.is_empty() {
                problems.push(format!("changed frozen tests: {}", frozen.join(", ")));
            }
            (!problems.is_empty()).then(|| problems.join("; "))
        };
        // A worker that changed nothing (it declined, or the card was already true)
        // passes every check, so without this it would look like finished work.
        let nothing_to_merge = !tests && changes.is_empty();
        let (rated, reasons) = classify(&changes, &self.config.charter.protected);
        let rated = rated.max(card.risk);
        let results = self
            .check_change(job, card, worktree, tests, cancelled.clone())
            .await?;
        for result in &results {
            self.note(
                job,
                "acceptance",
                self.redact(serde_json::to_value(result).map_err(StoreError::Json)?),
            )?;
        }
        let status = if *cancelled.borrow() {
            JobStatus::Cancelled
        } else if forbidden.is_none()
            && !nothing_to_merge
            && results.iter().all(|r| r.exit == Some(0))
        {
            JobStatus::Succeeded
        } else {
            JobStatus::Failed
        };
        fs::write(
            self.results_path(job.id)?,
            serde_json::to_string(&results).map_err(StoreError::Json)?,
        )?;
        self.finish(job.id, |j| {
            j.status = status;
            j.risk = Some(rated);
            j.risk_reasons = reasons;
            j.session_id = outcome.session_id;
            j.usage = outcome.usage;
            let explained = forbidden.is_some();
            let said = forbidden.or(outcome.final_text);
            // A worker that stops without a word leaves nothing to read; say why it failed.
            let note = (status == JobStatus::Failed && !explained)
                .then(|| failure_note(&results, changes.len()));
            j.summary = match (said.filter(|t| !t.trim().is_empty()), note) {
                (Some(said), Some(note)) => Some(format!("{said}\n\npitcrew: {note}")),
                (Some(said), None) => Some(said),
                (None, note) => note,
            }
            .map(|t| clip(&t, SUMMARY_CHARS));
        })?;
        if status == JobStatus::Succeeded {
            self.auto_merge(job.id, card).await;
        } else if status == JobStatus::Failed {
            self.strike(card, "a job failed its checks");
        }
        Ok(())
    }

    /// Counts a failure against the card's epic, pausing the epic if that makes
    /// three in a day. A card with no epic has only its own ladder: the engineer
    /// levels, then "needs re-planning".
    fn strike(&self, card: &TaskCard, why: &str) {
        let Some(area) = card.epic.clone() else {
            return;
        };
        let paused = crate::breaker::strike(self.repo.root(), &area, why, now_ms());
        if paused.unwrap_or(false) {
            let data = json!({"area": area, "why": why});
            // A lost log line must not change what happened to the job.
            let _ = self.log.append(&Record::new("breaker", data));
        }
    }

    /// Merges a finished change by itself when the founder's approved charter
    /// trusts this kind of work and the change is low risk. Never an error: a
    /// change that isn't merged just waits in the inbox.
    async fn auto_merge(&self, id: Ulid, card: &TaskCard) {
        // Background work always waits for the founder.
        if card.backlog_goal.is_some() || self.config.charter.autonomy_of(card.kind) != Autonomy::L2
        {
            return;
        }
        let root = self.repo.root();
        let trusted = crate::charter::approved(root).unwrap_or(false)
            && crate::charter::digest(root).ok() == self.charter;
        let low = self
            .store
            .get(id)
            .is_ok_and(|j| j.risk == Some(Risk::Low) && j.status == JobStatus::Succeeded);
        let verdict = if !trusted {
            Err("the charter isn't approved as this pitcrew started it".to_string())
        } else if !low {
            Err("the change isn't low risk".to_string())
        } else {
            self.apply(id, Approver::Policy)
                .await
                .map_err(|e| e.to_string())
        };
        let Ok(job) = self.store.get(id) else {
            return;
        };
        let (kind, data) = match verdict {
            Ok(()) => ("auto_merge", json!({"kind": card.kind})),
            Err(why) => ("auto_merge_skipped", json!({"kind": card.kind, "why": why})),
        };
        // A lost log line must not change what happened to the change.
        let _ = self.note(&job, kind, data);
    }

    fn results_path(&self, id: Ulid) -> Result<PathBuf, JobError> {
        let dir = self.repo.root().join(".pitcrew/results");
        fs::create_dir_all(&dir)?;
        Ok(dir.join(format!("{id}.json")))
    }

    /// Runs the checks on a change. A check that can't find a file may only be
    /// missing it from a sparse checkout: the worktree is then widened to
    /// everything, once, and the checks run again.
    async fn check_change(
        &self,
        job: &Job,
        card: &TaskCard,
        worktree: &Worktree,
        tests_only: bool,
        cancelled: watch::Receiver<bool>,
    ) -> Result<Vec<CommandResult>, JobError> {
        let results = self
            .accept(card, &worktree.path, tests_only, cancelled.clone())
            .await?;
        let lost = results
            .iter()
            .any(|r| r.exit != Some(0) && names_a_missing_file(&r.tail));
        if !(self.is_sparse(card) && lost && self.repo.widen_all(worktree).is_ok()) {
            return Ok(results);
        }
        self.note(
            job,
            "widened",
            json!({"why": "a check couldn't find a file"}),
        )?;
        self.accept(card, &worktree.path, tests_only, cancelled)
            .await
    }

    /// Checks a change, cheapest first: the project's formatter, then its
    /// linter, then the card's commands. A failed formatter or linter stops
    /// there; the card's commands all run, so the hub sees every result.
    async fn accept(
        &self,
        card: &TaskCard,
        worktree: &Path,
        tests_only: bool,
        cancelled: watch::Receiver<bool>,
    ) -> Result<Vec<CommandResult>, JobError> {
        let mut results = Vec::new();
        // These come from the user's own configuration, so need no allowing.
        // Tests written before the code can't pass a linter's or the card's checks yet.
        let project = [&self.config.verify.fmt, &self.config.verify.lint];
        let wanted = if tests_only { 1 } else { 2 };
        for command in project.into_iter().take(wanted).flatten() {
            let result = match verify::words(command) {
                Ok(words) => run_command(command, words, worktree, cancelled.clone()).await?,
                Err(e) => CommandResult::refused(command, e.to_string()),
            };
            let passed = result.exit == Some(0);
            results.push(result);
            if !passed {
                return Ok(results);
            }
        }
        if tests_only {
            return Ok(results);
        }
        let asked = card.acceptance.commands.iter();
        for command in asked.filter(|c| !c.trim().is_empty()) {
            results.push(match verify::check(command, &self.config.verify.allow) {
                Ok(words) => run_command(command, words, worktree, cancelled.clone()).await?,
                Err(e) => CommandResult::refused(command, e.to_string()),
            });
        }
        Ok(results)
    }

    /// The first prompt of a build job: the card, and why an earlier attempt failed.
    fn build_prompt(&self, job: &Job, card: &TaskCard) -> String {
        let mut prompt = if job.purpose == Purpose::Tests {
            self.tests_prompt(card)
        } else {
            let bundled = !job.arm.as_deref().is_some_and(|a| a.contains(":control:"));
            self.brief_with(card, bundled) + NO_COMMIT
        };
        if let Some(feedback) = &job.feedback {
            let _ = write!(
                prompt,
                "\nA previous attempt was not accepted:\n{}\nAvoid these problems this time.\n",
                clip(feedback, SUMMARY_CHARS)
            );
        }
        prompt
    }

    /// What QA is given: the card, and the instruction to write only its tests.
    fn tests_prompt(&self, card: &TaskCard) -> String {
        format!(
            "{}\nWrite the tests for this task, and nothing else. Put them at exactly these \
             paths:\n{}\nDo not write the implementation. The tests are expected to fail until \
             the feature exists. Do not commit; pitcrew commits your changes. End with a summary \
             of at most 10 lines.\n",
            self.brief(card),
            card.frozen_tests.iter().fold(String::new(), |mut out, p| {
                let _ = writeln!(out, "- {p}");
                out
            })
        )
    }

    /// What a reviewer is given: the card and a diff, and how to answer.
    fn review_prompt(&self, card: &TaskCard, diff: &str) -> String {
        format!(
            "You are reviewing a change that another worker made for the task below. Review \
             only: do not edit files.\n\n{}\nThe change, as a diff:\n{}\n\nCheck that the \
             change does what the task asks, keeps the interfaces and touches nothing it should \
             not. End your answer with one line of JSON exactly like \
             {{\"approve\": true, \"reasons\": [\"short reason\"]}}; use false if the change \
             should not be merged.\n",
            self.brief(card),
            clip(diff, DIFF_CHARS)
        )
    }

    /// The task itself: goal, checks, scope, interfaces and background.
    fn brief(&self, card: &TaskCard) -> String {
        self.brief_with(card, true)
    }

    /// `brief`, with or without the context bundle.
    fn brief_with(&self, card: &TaskCard, bundled: bool) -> String {
        let list = |items: &[String]| {
            items.iter().fold(String::new(), |mut out, item| {
                // Writing to a String can't fail.
                let _ = writeln!(out, "- {item}");
                out
            })
        };
        let mut p = format!("Task {}: {}\n\nGoal:\n{}\n", card.id, card.title, card.goal);
        let mut section = |heading: &str, items: &[String]| {
            if !items.is_empty() {
                let _ = write!(p, "\n{heading}\n{}", list(items));
            }
        };
        section("It is done when:", &card.acceptance.criteria);
        section(
            "These commands must pass; run them before finishing:",
            &card.acceptance.commands,
        );
        section(
            "Files in scope (change others only if you must, and say so):",
            &card.files_in_scope,
        );
        section(
            "Do not change these; a change to them fails the task:",
            &card
                .do_not_change
                .iter()
                .chain(&card.frozen_tests)
                .cloned()
                .collect::<Vec<_>>(),
        );
        let contracts: Vec<String> = card
            .contracts
            .iter()
            .map(|c| format!("{} {}: {}", c.kind, c.name, c.shape))
            .collect();
        section("Keep these interfaces exactly:", &contracts);
        if let Some(context) = bundled.then(|| self.bundle(card)).flatten() {
            p.push_str(&context);
            return p;
        }
        let conventions = "conventions.md".to_string();
        for reference in std::iter::once(&conventions).chain(&card.context_refs) {
            if let Some(text) = pitcrew_brain::read(&self.brain(), reference) {
                let _ = write!(p, "\n--- {reference} ---\n{}\n", clip(&text, REF_CHARS));
            }
        }
        p
    }

    /// The card's context bundle, when `[brain] bundle` is on and it can be built.
    fn bundle(&self, card: &TaskCard) -> Option<String> {
        if !self.config.brain.bundle {
            return None;
        }
        let outline = pitcrew_brain::map::outline(self.repo.root()).unwrap_or_default();
        let index = pitcrew_brain::search::Index::build(&self.brain(), &outline).ok()?;
        let bundle = pitcrew_brain::bundle::build(
            &self.brain(),
            &index,
            card,
            self.config.brain.budget_tokens,
        );
        let mut text = bundle.text;
        if !bundle.dropped.is_empty() {
            let _ = write!(
                text,
                "\nMore context exists that didn't fit: {}\n",
                bundle.dropped.join(", ")
            );
        }
        Some(text)
    }

    fn redact(&self, mut data: Value) -> Value {
        if self.config.logs.redact {
            redact_strings(&mut data);
        }
        data
    }

    /// Waits until the job ends, is paused, or `limit` passes, and returns it.
    pub async fn wait(&self, id: Ulid, limit: Duration) -> Result<Job, JobError> {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            let job = self.store.get(id)?;
            // A job that has ended may still be writing its ledger and log.
            let busy = match job.status {
                JobStatus::Queued | JobStatus::Running => true,
                JobStatus::Paused => false,
                _ => self.active().contains_key(&id),
            };
            if !busy || tokio::time::Instant::now() >= deadline {
                return Ok(job);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The short report on a job.
    pub fn result(&self, id: Ulid) -> Result<JobResult, JobError> {
        let job = self.store.get(id)?;
        let acceptance = match fs::read_to_string(self.results_path(id)?) {
            Ok(text) => serde_json::from_str(&text).map_err(StoreError::Json)?,
            Err(_) => Vec::new(),
        };
        let diffstat = self
            .worktree_of(&job)
            .and_then(|wt| self.repo.diffstat(&wt).ok())
            .map(
                |DiffStat {
                     files,
                     insertions,
                     deletions,
                 }| (files, insertions, deletions),
            );
        Ok(JobResult {
            job_id: job.id,
            card_id: job.card_id,
            cli: job.cli,
            model: job.model,
            attempt: job.attempt,
            status: job.status,
            summary: job.summary,
            diffstat,
            acceptance,
            usage: job.usage,
            resume_at_ms: job.resume_at_ms,
            risk: job.risk,
            risk_reasons: job.risk_reasons,
            worktree: job.worktree,
            reviews: job.reviews,
        })
    }

    /// Jobs, oldest first.
    pub fn list(&self, filter: &JobFilter) -> Result<Vec<Job>, JobError> {
        Ok(self.store.list(filter)?)
    }

    /// The job's worktree, if it still exists.
    fn worktree_of(&self, job: &Job) -> Option<Worktree> {
        let path = job.worktree.clone()?;
        let name = format!("{}-{}", job.card_id, job.attempt);
        // Only ever a folder pitcrew itself made.
        (path == self.repo.root().join(WORKTREE_DIR).join(name) && path.exists())
            .then(|| Worktree {
                path,
                branch: job.branch.clone().unwrap_or_default(),
                base: String::new(),
            })
            .and_then(|mut wt| {
                wt.base = self.repo.merge_base(&wt).ok()?;
                Some(wt)
            })
    }

    /// The job's change as a unified diff.
    pub fn diff(&self, id: Ulid, path: Option<&str>) -> Result<String, JobError> {
        let job = self.store.get(id)?;
        if let Some(wt) = self.worktree_of(&job) {
            return Ok(self.repo.diff(&wt, path)?);
        }
        // A merged job's worktree is gone; what it brought in is on the branch.
        match job.merged_commit {
            Some(commit) => Ok(self.repo.merge_diff(&commit)?),
            None => Err(JobError::State(
                "this job has no worktree to compare".into(),
            )),
        }
    }

    /// The founder takes a merged change back out of their branch with a new
    /// commit that undoes it. History is kept. The change is flagged, so it
    /// counts against the CLI that wrote it when autonomy is earned. Returns the
    /// new commit.
    pub fn undo(&self, id: Ulid) -> Result<String, JobError> {
        let job = self.store.get(id)?;
        if job.status != JobStatus::Merged || job.purpose == Purpose::Review {
            return Err(JobError::State(format!(
                "job {id} is {}; only a merged change can be undone",
                job.status.as_str()
            )));
        }
        if job.undone.is_some() {
            return Err(JobError::State("this change was already undone".into()));
        }
        let Some(commit) = job.merged_commit.clone() else {
            return Err(JobError::State(
                "pitcrew didn't record where this change was merged; revert it with git".into(),
            ));
        };
        if !self.repo.is_merge_on_branch(&commit) {
            return Err(JobError::State(
                "that merge isn't on your current branch; switch to the branch it went to".into(),
            ));
        }
        let message = format!("pitcrew: undo {} by {}", job.card_id, job.cli);
        let reverted = self.repo.revert_merge(&commit, &message)?;
        let job = self.store.update(id, |j| {
            j.undone = Some(reverted.clone());
            j.flagged = Some("undone by the founder".into());
        })?;
        self.note(&job, "undone", json!({"merge": commit, "revert": reverted}))?;
        Ok(reverted)
    }

    /// Stops a queued or running job.
    pub fn cancel(&self, id: Ulid) -> Result<(), JobError> {
        if let Some(cancel) = self.active().get(&id) {
            let _ = cancel.send(true);
            return Ok(());
        }
        // Left over from a pitcrew that stopped; nothing is running it.
        self.finish(id, |j| {
            if matches!(
                j.status,
                JobStatus::Queued | JobStatus::Running | JobStatus::Paused
            ) {
                j.status = JobStatus::Cancelled;
            }
        })
    }

    /// Removes the worktrees of jobs that ended before `cutoff_ms` without
    /// leaving work to apply. Successful jobs not yet applied are kept.
    pub fn gc(&self, cutoff_ms: u64) -> Result<Vec<PathBuf>, JobError> {
        let mut removed = Vec::new();
        for job in self.store.list(&JobFilter::default())? {
            let done = matches!(
                job.status,
                JobStatus::Failed | JobStatus::Cancelled | JobStatus::Rejected | JobStatus::Merged
            );
            if !done || job.ended_ms.is_none_or(|t| t > cutoff_ms) {
                continue;
            }
            if let Some(wt) = self.worktree_of(&job) {
                self.repo.remove(&wt)?;
                removed.push(wt.path);
            }
        }
        Ok(removed)
    }

    /// Runs the whole suite on the merged result in a copy, and moves the
    /// user's branch only if it passes, so that branch never breaks.
    async fn merge_if_green(
        &self,
        job: &Job,
        wt: &Worktree,
        full: &str,
        message: &str,
    ) -> Result<(), JobError> {
        let words = verify::words(full).map_err(|e| JobError::State(e.to_string()))?;
        let trial = self.repo.trial(wt, message)?;
        let (_keep, never) = watch::channel(false);
        let result = run_command(full, words, &trial.path, never).await;
        let landed = match result {
            Ok(check) if check.exit == Some(0) => self.repo.land(&trial).map_err(Into::into),
            Ok(check) => {
                self.note(
                    job,
                    "merge_refused",
                    self.redact(serde_json::to_value(&check).map_err(StoreError::Json)?),
                )?;
                Err(JobError::State(format!(
                    "not merged: `{full}` fails once this change is merged\n{}",
                    check.tail
                )))
            }
            Err(e) => Err(e),
        };
        self.repo.discard(&trial)?;
        landed
    }

    /// The rules the hub must meet to merge a change; the founder is exempt.
    /// A reviewer's rejection stops it, a high-risk change is the founder's, and
    /// a medium-risk one needs an approving review from another vendor.
    fn hub_may_apply(&self, job: &Job) -> Result<(), JobError> {
        let rejections: Vec<&str> = job
            .reviews
            .iter()
            .filter(|r| !r.approve)
            .flat_map(|r| r.reasons.iter().map(String::as_str))
            .collect();
        if job.status == JobStatus::Rejected || job.reviews.iter().any(|r| !r.approve) {
            return Err(JobError::State(format!(
                "a reviewer rejected this change ({}); fix it and try again, or the founder \
                 can merge it with `pitcrew apply {}`",
                rejections.join("; "),
                job.id
            )));
        }
        if job.risk == Some(Risk::High) {
            return Err(JobError::State(format!(
                "this change is high risk ({}); the founder has to merge it with \
                 `pitcrew apply {}`",
                job.risk_reasons.join("; "),
                job.id
            )));
        }
        let author = self.config.vendor(&job.cli);
        let independent = job.reviews.iter().any(|r| r.approve && r.vendor != author);
        if job.risk == Some(Risk::Medium) && !independent {
            return Err(JobError::State(format!(
                "this change is medium risk ({}); get an approving review from another vendor \
                 first (the review tool)",
                job.risk_reasons.join("; ")
            )));
        }
        Ok(())
    }

    /// The founder turns down a change that is waiting. The reason is told to
    /// the next attempt at the card.
    pub fn reject(&self, id: Ulid, reason: &str) -> Result<(), JobError> {
        let job = self.store.get(id)?;
        if job.purpose == Purpose::Review || job.status != JobStatus::Succeeded {
            return Err(JobError::State(format!(
                "job {id} is {}; only a successful build can be rejected",
                job.status.as_str()
            )));
        }
        let reason = clip(reason.trim(), 2_000);
        let job = self.store.update(id, |j| {
            j.status = JobStatus::Rejected;
            j.rejected_because = (!reason.is_empty()).then(|| reason.clone());
        })?;
        self.note(&job, "rejected", json!({"by": "founder", "reason": reason}))?;
        Ok(())
    }

    /// Merges a successful job into the user's branch and removes its worktree.
    /// Calling this is the approval. A high-risk change needs the founder.
    pub async fn apply(&self, id: Ulid, approver: Approver) -> Result<(), JobError> {
        let job = self.store.get(id)?;
        if job.purpose == Purpose::Review {
            return Err(JobError::State(
                "a review has no change to apply; apply the job it reviewed".into(),
            ));
        }
        let founder = approver == Approver::Founder;
        let overriding = founder && job.status == JobStatus::Rejected;
        // A rejected job gets through to the checks below, which tell the hub why not.
        let decided = matches!(
            job.status,
            JobStatus::Succeeded | JobStatus::Approved | JobStatus::Rejected
        );
        if !decided {
            return Err(JobError::State(format!(
                "only a successful job can be applied; this one is {}",
                job.status.as_str()
            )));
        }
        if !founder {
            self.hub_may_apply(&job)?;
        }
        let wt = self
            .worktree_of(&job)
            .ok_or_else(|| JobError::State("this job's worktree is gone".into()))?;
        let message = format!("pitcrew: apply {} by {}", job.card_id, job.cli);
        let files: Vec<String> = self
            .repo
            .changes(&wt)
            .map(|changes| changes.into_iter().map(|(path, _)| path).collect())
            .unwrap_or_default();
        let approve = |job: &Job| {
            if matches!(job.status, JobStatus::Succeeded | JobStatus::Rejected) {
                self.store.update(id, |j| j.status = JobStatus::Approved)?;
            }
            Ok::<_, JobError>(())
        };
        if overriding {
            self.note(&job, "founder_override", json!({"reviews": job.reviews}))?;
        }
        if let Some(full) = self.config.verify.full.clone() {
            if let Err(e) = self.merge_if_green(&job, &wt, &full, &message).await {
                if let (JobError::State(_), Ok(card)) = (&e, self.card(&job.card_id)) {
                    self.strike(&card, "the merge gate refused a change");
                }
                return Err(e);
            }
            approve(&job)?;
        } else {
            approve(&job)?;
            self.repo.apply(&wt, &message)?;
        }
        self.finish(id, |j| j.status = JobStatus::Merged)?;
        // Kept so that the merge can be taken back out later.
        let merged = self
            .repo
            .head()
            .ok()
            .filter(|c| self.repo.is_merge_on_branch(c));
        if let Some(commit) = merged {
            self.store.update(id, |j| j.merged_commit = Some(commit))?;
        }
        self.summarise(&job, &files);
        self.remember(&job);
        self.learn(&job, &files);
        self.repo.remove(&wt)?;
        Ok(())
    }
}

/// The group a card counts in for sharing workers: its epic, else itself.
fn epic_of(card: &TaskCard) -> String {
    card.epic.clone().unwrap_or_else(|| card.id.clone())
}

/// Whether a command's output says that a file wasn't there.
fn names_a_missing_file(output: &str) -> bool {
    let output = output.to_ascii_lowercase();
    [
        "no such file",
        "not found",
        "cannot find",
        "could not find",
        "does not exist",
    ]
    .iter()
    .any(|phrase| output.contains(phrase))
}

/// Why a tests job's change is not acceptable, if it isn't: it may write only
/// the card's test files, and must write at least one.
fn tests_problem(card: &TaskCard, changes: &[Change]) -> Option<String> {
    let outside: Vec<&str> = changes
        .iter()
        .map(|c| c.path.as_str())
        .filter(|path| !card.frozen_tests.iter().any(|e| is_within(path, e)))
        .collect();
    if !outside.is_empty() {
        return Some(format!(
            "tests jobs may only write their test files ({}); changed: {}",
            card.frozen_tests.join(", "),
            outside.join(", ")
        ));
    }
    changes
        .is_empty()
        .then(|| "no test file was written".to_string())
}

/// Shortens text, saying that it did.
fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}\n[cut]", text.get(..end).unwrap_or_default()),
        None => text.to_string(),
    }
}

/// Replaces free text in a log record with its length.
fn redact_strings(value: &mut Value) {
    match value {
        Value::String(s) => *s = format!("[redacted {} bytes]", s.len()),
        Value::Array(items) => items.iter_mut().for_each(redact_strings),
        Value::Object(map) => map
            .iter_mut()
            // The record's own labels stay readable.
            .filter(|(key, _)| !matches!(key.as_str(), "type" | "code"))
            .for_each(|(_, v)| redact_strings(v)),
        _ => {}
    }
}

/// Why a change failed its checks, in a line a person can act on.
fn failure_note(results: &[CommandResult], changed_files: usize) -> String {
    let nothing = if changed_files == 0 {
        "the worker changed no files; "
    } else {
        ""
    };
    match results.iter().find(|r| r.exit != Some(0)) {
        Some(r) => {
            let code = r
                .exit
                .map_or_else(|| "no exit code".into(), |c| format!("exit {c}"));
            let tail = r.tail.lines().next().unwrap_or_default();
            format!("{nothing}the check `{}` failed ({code}): {tail}", r.cmd)
        }
        None if changed_files == 0 => {
            "the worker changed no files, so there is nothing to merge".into()
        }
        None => format!("{nothing}the change was refused"),
    }
}

impl JobManager {
    /// The commands a worker may run to check its own work: the card's acceptance
    /// commands and the configured fmt, lint and full checks, each once.
    fn checking_commands(&self, card: &TaskCard) -> Vec<String> {
        let mut all: Vec<String> = card.acceptance.commands.clone();
        let verify = &self.config.verify;
        all.extend(
            [&verify.fmt, &verify.lint, &verify.full]
                .into_iter()
                .flatten()
                .cloned(),
        );
        let mut seen = std::collections::BTreeSet::new();
        all.retain(|c| seen.insert(c.clone()));
        all
    }
}
