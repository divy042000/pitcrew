//! `pitcrew.toml`: settings, defaults and friendly errors.

use std::collections::BTreeMap;
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::card::{CardKind, Difficulty};
use crate::event::Permission;
use crate::org::Role;

/// The configuration format this version understands.
pub const CONFIG_VERSION: u32 = 1;

/// CLIs pitcrew has built-in support for.
pub const BUILT_IN_CLIS: [&str; 3] = ["claude", "codex", "agy"];

/// Route entry meaning "the hub keeps this work".
pub const HUB_ROUTE: &str = "hub";

/// The company behind a built-in CLI.
#[must_use]
pub fn built_in_vendor(cli: &str) -> Option<&'static str> {
    match cli {
        "claude" => Some("anthropic"),
        "codex" => Some("openai"),
        "agy" => Some("google"),
        _ => None,
    }
}

/// Settings for one worker CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RunnerConfig {
    /// Whether the router may use it. Claude Code is off unless you turn it on.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Full path to the program, if it isn't on PATH.
    #[serde(default)]
    pub path: Option<PathBuf>,
    /// Jobs it may run at once.
    #[serde(default = "default_parallel")]
    pub max_parallel: u32,
    /// Minutes one run may take before it is stopped and the job fails. Antigravity shows
    /// nothing until a run ends, so this is the only way a stuck run is noticed.
    #[serde(default = "default_timeout_minutes")]
    pub timeout_minutes: u32,
    /// Run this runner with a CLI pitcrew knows (`claude`, `codex` or `agy`),
    /// under another name: one runner per account, each with its own `env`.
    #[serde(default)]
    pub driver: Option<String>,
    /// Command for a runner that isn't built in.
    #[serde(default)]
    pub command: Option<Vec<String>>,
    /// Company behind a runner that isn't built in, such as `"mistral"`. Used to
    /// keep approvals independent.
    #[serde(default)]
    pub vendor: Option<String>,
    /// Plain settings given to this runner's process, such as the folder that
    /// holds one account's sign-in. Two runners with different values here are
    /// two accounts of the same CLI. Names that hold secrets are refused.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Why an environment variable can't be set from the configuration, if so.
#[must_use]
pub fn env_refusal(name: &str) -> Option<&'static str> {
    let upper = name.to_ascii_uppercase();
    let secret = ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "AUTH"];
    if secret.iter().any(|word| upper.contains(word)) {
        return Some("it looks like it holds a secret; sign in with the CLI itself instead");
    }
    if upper == "PATH" || upper.starts_with("LD_") || upper.starts_with("DYLD_") {
        return Some("it would change which programs are run");
    }
    if name.is_empty() || name.contains('=') || name.contains('\0') {
        return Some("it isn't a valid variable name");
    }
    None
}

fn default_parallel() -> u32 {
    2
}

fn default_timeout_minutes() -> u32 {
    30
}

impl Default for RunnerConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            path: None,
            max_parallel: default_parallel(),
            timeout_minutes: default_timeout_minutes(),
            command: None,
            driver: None,
            vendor: None,
            env: BTreeMap::new(),
        }
    }
}

/// One choice in a route: `"codex"` or `{ cli = "codex", model = "..." }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RoutePick {
    /// A runner with its default model.
    Cli(String),
    /// A runner with a chosen model.
    Model {
        /// Runner name.
        cli: String,
        /// Model name.
        model: String,
    },
}

impl RoutePick {
    /// The runner name.
    #[must_use]
    pub fn cli(&self) -> &str {
        match self {
            Self::Cli(cli) | Self::Model { cli, .. } => cli,
        }
    }
}

/// Permission settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Permissions {
    /// What a worker gets unless a task needs less.
    #[serde(default)]
    pub default: Permission,
    /// Whether full access may ever be used.
    #[serde(default)]
    pub allow_full: bool,
}

/// Routing settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Routing {
    /// Who reviews a change.
    #[serde(default = "default_reviewer")]
    pub reviewer: String,
    /// Which workers to try, in order, for each difficulty.
    #[serde(default)]
    pub difficulty: BTreeMap<String, RouteList>,
    /// Choose among a role's available staff by how each has done on earlier
    /// cards, instead of taking the first listed. Off until it has been measured
    /// to help.
    #[serde(default)]
    pub learned: bool,
}

/// A single route (`"hub"`) or an ordered list of choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum RouteList {
    /// One choice.
    One(RoutePick),
    /// Choices in order of preference.
    Many(Vec<RoutePick>),
}

impl RouteList {
    /// The choices in order.
    #[must_use]
    pub fn picks(&self) -> &[RoutePick] {
        match self {
            Self::One(p) => std::slice::from_ref(p),
            Self::Many(v) => v,
        }
    }
}

fn default_reviewer() -> String {
    "other-vendor".into()
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            reviewer: default_reviewer(),
            difficulty: BTreeMap::new(),
            learned: false,
        }
    }
}

/// What pitcrew may run to check a worker's change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Verify {
    /// How allowed commands start, for example `"cargo test"`. Empty allows none.
    #[serde(default)]
    pub allow: Vec<String>,
    /// Formatter check run on every change, such as `"cargo fmt --check"`.
    #[serde(default)]
    pub fmt: Option<String>,
    /// Linter run on every change, after the formatter.
    #[serde(default)]
    pub lint: Option<String>,
    /// The whole test suite. When set, a change is merged only if it passes on
    /// the merged result.
    #[serde(default)]
    pub full: Option<String>,
}

/// How much an agent may do on its own for one kind of card.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "UPPERCASE")]
pub enum Autonomy {
    /// Proposals only: agents may plan the work but not start it.
    L0,
    /// Agents do the work; every change waits for approval.
    #[default]
    L1,
    /// Low-risk changes are merged without waiting, once the charter is approved.
    L2,
}

/// What only a person may change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Charter {
    /// Files and folders whose changes always need you, such as `"docs/legal"`.
    #[serde(default)]
    pub protected: Vec<String>,
    /// Autonomy by kind of card. A kind that isn't listed is `L1`.
    #[serde(default)]
    pub autonomy: BTreeMap<CardKind, Autonomy>,
    /// Weekly token allowance by worker, used to keep work inside what you want spent.
    #[serde(default)]
    pub weekly_tokens: BTreeMap<String, u64>,
}

impl Charter {
    /// The autonomy level for `kind`.
    #[must_use]
    pub fn autonomy_of(&self, kind: CardKind) -> Autonomy {
        self.autonomy.get(&kind).copied().unwrap_or_default()
    }
}

/// Largest `[mcp] wait_s`: a hub that waits longer than this on one call is
/// likely to time the call out.
pub const MAX_WAIT_S: u64 = 300;

/// How pitcrew answers the hub's tool calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct McpSettings {
    /// Seconds `job_wait` blocks at most, 1 to 300. Keep it below the time your
    /// hub allows a tool call to take.
    #[serde(default = "default_wait_s")]
    pub wait_s: u64,
}

fn default_wait_s() -> u64 {
    50
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            wait_s: default_wait_s(),
        }
    }
}

/// The events a notification can be sent for.
pub const NOTIFY_EVENTS: [&str; 6] = ["review", "done", "failed", "paused", "recovered", "merged"];

/// A program that tells you when something needs you. pitcrew runs it without
/// a shell and sends nothing over the network itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Notify {
    /// The program and its arguments. It gets `PITCREW_EVENT`, `PITCREW_MESSAGE`,
    /// `PITCREW_JOB`, `PITCREW_CARD` and `PITCREW_CLI` in its environment.
    #[serde(default)]
    pub command: Option<Vec<String>>,
    /// Which events to run it for: review (a high-risk change waits for you),
    /// done, failed, paused, recovered and merged.
    #[serde(default = "default_notify_on")]
    pub on: Vec<String>,
}

fn default_notify_on() -> Vec<String> {
    ["review", "failed", "paused", "recovered"]
        .map(String::from)
        .to_vec()
}

impl Default for Notify {
    fn default() -> Self {
        Self {
            command: None,
            on: default_notify_on(),
        }
    }
}

/// How the scheduler shares workers between epics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Scheduler {
    /// Most cards of one epic running at once, so no epic takes every worker.
    /// 0 means no limit.
    #[serde(default = "default_per_epic")]
    pub per_epic: usize,
}

fn default_per_epic() -> usize {
    2
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            per_epic: default_per_epic(),
        }
    }
}

/// Background work: low-risk goals worked on only when a CLI would otherwise
/// waste its allowance. Off unless turned on here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Backlog {
    /// Allow background work at all.
    #[serde(default)]
    pub enabled: bool,
    /// What background work may aim at, such as "raise test coverage". A backlog
    /// card names one by its position.
    #[serde(default)]
    pub goals: Vec<String>,
    /// The share of a window's allowance held back for your own work.
    #[serde(default = "default_reserve")]
    pub reserve: f64,
    /// Stop starting background work while this many of its changes wait for you.
    #[serde(default = "default_max_unreviewed")]
    pub max_unreviewed: usize,
    /// Background changes you haven't looked at in this many days are dropped.
    #[serde(default = "default_stale_days")]
    pub stale_days: u64,
    /// Minutes the hub must have been unused before background work starts.
    #[serde(default = "default_quiet_minutes")]
    pub quiet_minutes: u64,
    /// Only start background work this close to a window's reset.
    #[serde(default = "default_reset_within")]
    pub reset_within_minutes: u64,
    /// The most tokens of background work per CLI per day. A CLI not listed gets none.
    #[serde(default)]
    pub daily_tokens: BTreeMap<String, u64>,
}

fn default_reserve() -> f64 {
    0.3
}
fn default_max_unreviewed() -> usize {
    10
}
fn default_stale_days() -> u64 {
    7
}
fn default_quiet_minutes() -> u64 {
    20
}
fn default_reset_within() -> u64 {
    60
}

impl Default for Backlog {
    fn default() -> Self {
        Self {
            enabled: false,
            goals: Vec::new(),
            reserve: default_reserve(),
            max_unreviewed: default_max_unreviewed(),
            stale_days: default_stale_days(),
            quiet_minutes: default_quiet_minutes(),
            reset_within_minutes: default_reset_within(),
            daily_tokens: BTreeMap::new(),
        }
    }
}

/// How usage windows are counted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UsageSettings {
    /// Hours in a usage window.
    #[serde(default = "default_window_hours")]
    pub window_hours: u64,
    /// How much a model's tokens count for, by `"cli:model"`. 1.0 when absent.
    #[serde(default)]
    pub weights: BTreeMap<String, f64>,
}

fn default_window_hours() -> u64 {
    5
}

impl Default for UsageSettings {
    fn default() -> Self {
        Self {
            window_hours: default_window_hours(),
            weights: BTreeMap::new(),
        }
    }
}

/// Settings for the shared brain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrainSettings {
    /// Give each worker a context bundle (conventions, the card's references,
    /// interfaces, summaries and search hits) within a token budget. Off until it
    /// has been measured to help.
    #[serde(default)]
    pub bundle: bool,
    /// The most tokens of context in a bundle.
    #[serde(default = "default_budget")]
    pub budget_tokens: usize,
    /// Cards that name this many files or fewer get a worktree holding only the
    /// folders those files are in. 0 turns it off. If a check then reports a
    /// missing file, the worktree is widened to everything and the checks rerun.
    #[serde(default)]
    pub sparse_max_files: usize,
    /// Let a worker continue the session of an earlier card of the same epic,
    /// instead of starting cold. Off until it has been measured to help.
    #[serde(default)]
    pub warm_sessions: bool,
    /// Cards one session may do before it is retired.
    #[serde(default = "default_session_cards")]
    pub max_cards_per_session: u32,
    /// Tokens one session may take in before it is retired.
    #[serde(default = "default_session_tokens")]
    pub max_session_tokens: u64,
}

fn default_session_cards() -> u32 {
    5
}

fn default_session_tokens() -> u64 {
    120_000
}

fn default_budget() -> usize {
    8_000
}

impl Default for BrainSettings {
    fn default() -> Self {
        Self {
            bundle: false,
            budget_tokens: default_budget(),
            sparse_max_files: 0,
            warm_sessions: false,
            max_cards_per_session: default_session_cards(),
            max_session_tokens: default_session_tokens(),
        }
    }
}

/// Log settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Logs {
    /// Keep lengths instead of prompt and output text.
    #[serde(default)]
    pub redact: bool,
}

/// Skills synced from the brain into each CLI's skills folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Skills {
    /// Relative folders where brain skills are copied.
    #[serde(default = "default_skill_targets")]
    pub targets: Vec<String>,
}

fn default_skill_targets() -> Vec<String> {
    vec![".claude/skills".into()]
}

impl Default for Skills {
    fn default() -> Self {
        Self {
            targets: default_skill_targets(),
        }
    }
}

/// The contents of `pitcrew.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Config {
    /// Format version.
    #[serde(default = "default_version")]
    pub config_version: u32,
    /// The CLI you talk to: `claude`, `codex` or `agy`.
    #[serde(default = "default_hub")]
    pub hub: String,
    /// Worker settings by name.
    #[serde(default)]
    pub runners: BTreeMap<String, RunnerConfig>,
    /// Permission settings.
    #[serde(default)]
    pub permissions: Permissions,
    /// Routing settings.
    #[serde(default)]
    pub routing: Routing,
    /// Log settings.
    #[serde(default)]
    pub logs: Logs,
    /// Shared brain settings.
    #[serde(default)]
    pub brain: BrainSettings,
    /// Project skills settings.
    #[serde(default)]
    pub skills: Skills,
    /// How usage windows are counted.
    #[serde(default)]
    pub usage: UsageSettings,
    /// Background work.
    #[serde(default)]
    pub backlog: Backlog,
    /// How the scheduler shares workers.
    #[serde(default)]
    pub scheduler: Scheduler,
    /// Telling you when something needs you.
    #[serde(default)]
    pub notify: Notify,
    /// How pitcrew answers the hub's tool calls.
    #[serde(default)]
    pub mcp: McpSettings,

    /// Commands pitcrew may run.
    #[serde(default)]
    pub verify: Verify,
    /// What only a person may change.
    #[serde(default)]
    pub charter: Charter,
    /// Roles by name, each staffed with CLIs and models.
    #[serde(default)]
    pub org: BTreeMap<String, Role>,
}

fn default_version() -> u32 {
    CONFIG_VERSION
}

fn default_hub() -> String {
    "claude".into()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: default_version(),
            hub: default_hub(),
            runners: BTreeMap::new(),
            permissions: Permissions::default(),
            routing: Routing::default(),
            logs: Logs::default(),
            brain: BrainSettings::default(),
            skills: Skills::default(),
            usage: UsageSettings::default(),
            backlog: Backlog::default(),
            scheduler: Scheduler::default(),
            notify: Notify::default(),
            mcp: McpSettings::default(),
            verify: Verify::default(),
            charter: Charter::default(),
            org: BTreeMap::new(),
        }
    }
}

/// Why a configuration was rejected.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Not valid TOML, or a value has the wrong type. The message shows the line.
    #[error("pitcrew.toml could not be read:\n{0}")]
    Syntax(#[from] toml::de::Error),
    /// A value is outside what pitcrew accepts.
    #[error("pitcrew.toml: {0}")]
    Invalid(String),
}

/// A configuration plus anything worth telling the user about it.
#[derive(Debug)]
pub struct LoadedConfig {
    /// The settings.
    pub config: Config,
    /// Unknown keys and similar, not fatal.
    pub warnings: Vec<String>,
}

impl Config {
    /// Parses and checks a configuration. Unknown keys become warnings so that
    /// an older pitcrew can read a newer file.
    pub fn from_toml(text: &str) -> Result<LoadedConfig, ConfigError> {
        let mut warnings = Vec::new();
        let de = toml::Deserializer::parse(text)?;
        let config: Config = serde_ignored::deserialize(de, |path| {
            warnings.push(format!("unknown setting `{path}` is ignored"));
        })?;
        config.validate()?;
        warnings.extend(config.check_org()?);
        warnings.extend(config.check_accounts());
        Ok(LoadedConfig { config, warnings })
    }

    /// Runners that would share one sign-in. They count against one limit, so
    /// a second one adds nothing and its usage window would be wrong.
    #[must_use]
    pub fn check_accounts(&self) -> Vec<String> {
        type Same<'a> = (
            &'a BTreeMap<String, String>,
            &'a Option<Vec<String>>,
            &'a Option<String>,
            &'a Option<PathBuf>,
        );
        let mut seen: BTreeMap<Same<'_>, &str> = BTreeMap::new();
        let mut warnings = Vec::new();
        for (name, runner) in &self.runners {
            if runner.enabled != Some(true) {
                continue;
            }
            let key = (&runner.env, &runner.command, &runner.driver, &runner.path);
            if let Some(first) = seen.insert(key, name) {
                warnings.push(format!(
                    "runners.{first} and runners.{name} run the same command with the same env, \
                     so they are one account; give each its own sign-in folder in `env`"
                ));
            }
        }
        warnings
    }

    /// The vendor of a runner: the built-in one, else `runners.<name>.vendor`,
    /// else the runner's own name.
    #[must_use]
    pub fn vendor(&self, cli: &str) -> String {
        if let Some(vendor) = built_in_vendor(cli) {
            return vendor.to_string();
        }
        self.runners
            .get(cli)
            .and_then(|r| {
                r.vendor
                    .clone()
                    .or_else(|| built_in_vendor(r.driver.as_deref()?).map(String::from))
            })
            .unwrap_or_else(|| cli.to_string())
    }

    /// The settings for `name`, with defaults filled in.
    #[must_use]
    pub fn runner(&self, name: &str) -> RunnerConfig {
        let mut runner = self.runners.get(name).cloned().unwrap_or_default();
        // Claude Code is opt-in; see the docs on vendor terms.
        runner.enabled = Some(runner.enabled.unwrap_or(name != "claude"));
        runner
    }

    /// Workers that may be used: enabled, and not the hub.
    #[must_use]
    pub fn workers(&self) -> Vec<String> {
        let mut names: Vec<String> = BUILT_IN_CLIS.iter().map(ToString::to_string).collect();
        names.extend(
            self.runners
                .keys()
                .filter(|k| !BUILT_IN_CLIS.contains(&k.as_str()))
                .cloned(),
        );
        names.retain(|n| *n != self.hub && self.runner(n).enabled == Some(true));
        names
    }

    /// The choices for a difficulty, using the built-in defaults when unset.
    #[must_use]
    pub fn route(&self, difficulty: Difficulty) -> Vec<RoutePick> {
        let (key, default): (_, &[&str]) = match difficulty {
            Difficulty::Trivial => ("trivial", &["agy", "codex"]),
            Difficulty::Routine => ("routine", &["codex", "agy"]),
            Difficulty::Hard => ("hard", &["codex", "agy"]),
            Difficulty::Architectural => ("architectural", &[HUB_ROUTE]),
        };
        match self.routing.difficulty.get(key) {
            Some(list) => list.picks().to_vec(),
            None => default
                .iter()
                .map(|c| RoutePick::Cli((*c).into()))
                .collect(),
        }
    }

    fn check_org(&self) -> Result<Vec<String>, ConfigError> {
        let known = |cli: &str| BUILT_IN_CLIS.contains(&cli) || self.runners.contains_key(cli);
        // Claude as a worker is opt-in, whichever CLI is the hub.
        let works = |cli: &str| self.runner(cli).enabled == Some(true);
        crate::org::check(&self.org, known, works, |cli| self.vendor(cli))
            .map_err(ConfigError::Invalid)
    }

    /// The checks on each `[runners.<name>]` section.
    fn validate_runners(&self) -> Result<(), ConfigError> {
        let invalid = |m: String| Err(ConfigError::Invalid(m));
        for (name, runner) in &self.runners {
            if runner.max_parallel == 0 {
                return invalid(format!("runners.{name}.max_parallel must be at least 1"));
            }
            if !(1..=1440).contains(&runner.timeout_minutes) {
                return invalid(format!(
                    "runners.{name}.timeout_minutes must be between 1 and 1440"
                ));
            }
            if runner.vendor.is_some() && BUILT_IN_CLIS.contains(&name.as_str()) {
                return invalid(format!(
                    "runners.{name}.vendor can't be changed for a built-in CLI"
                ));
            }
            if let Some((var, why)) = runner
                .env
                .keys()
                .find_map(|var| env_refusal(var).map(|why| (var, why)))
            {
                return invalid(format!("runners.{name}.env.{var} is refused: {why}"));
            }
            if let Some(driver) = &runner.driver
                && (!BUILT_IN_CLIS.contains(&driver.as_str())
                    || BUILT_IN_CLIS.contains(&name.as_str()))
            {
                return invalid(format!(
                    "runners.{name}.driver must be claude, codex or agy, and only for a runner you \
                     name yourself"
                ));
            }
            if !BUILT_IN_CLIS.contains(&name.as_str())
                && runner.driver.is_none()
                && runner.command.as_ref().is_none_or(Vec::is_empty)
            {
                return invalid(format!(
                    "runners.{name} isn't built in, so it needs `command = [...]`"
                ));
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |m: String| Err(ConfigError::Invalid(m));
        if self.config_version != CONFIG_VERSION {
            return invalid(format!(
                "config_version {} is not supported; this pitcrew reads version {CONFIG_VERSION}",
                self.config_version
            ));
        }
        if !(1..=MAX_WAIT_S).contains(&self.mcp.wait_s) {
            return invalid(format!(
                "mcp.wait_s must be between 1 and {MAX_WAIT_S}, not {}",
                self.mcp.wait_s
            ));
        }
        if !BUILT_IN_CLIS.contains(&self.hub.as_str()) {
            return invalid(format!(
                "hub `{}` must be one of claude, codex or agy",
                self.hub
            ));
        }
        if let Some(bad) = self
            .notify
            .on
            .iter()
            .find(|e| !NOTIFY_EVENTS.contains(&e.as_str()))
        {
            return invalid(format!(
                "notify.on has `{bad}`; the events are {}",
                NOTIFY_EVENTS.join(", ")
            ));
        }
        if self.notify.command.as_ref().is_some_and(Vec::is_empty) {
            return invalid("notify.command is empty; give a program or leave it out".into());
        }
        if self.permissions.default == Permission::Full {
            return invalid("permissions.default can't be \"full\"; use read_only or edit".into());
        }
        self.validate_runners()?;
        let allow = self.verify.allow.iter().map(|c| ("allow", c));
        let checks = [
            ("fmt", &self.verify.fmt),
            ("lint", &self.verify.lint),
            ("full", &self.verify.full),
        ]
        .into_iter()
        .filter_map(|(key, c)| c.as_ref().map(|c| (key, c)));
        for (key, command) in allow.chain(checks) {
            if let Err(e) = crate::verify::words(command) {
                return invalid(format!("verify.{key}: {e}"));
            }
        }
        for target in &self.skills.targets {
            let path = std::path::Path::new(target);
            let valid = !target.is_empty()
                && !path.is_absolute()
                && path.components().all(|c| {
                    matches!(
                        c,
                        std::path::Component::Normal(_) | std::path::Component::CurDir
                    )
                });
            if !valid {
                return invalid(format!(
                    "skills.targets entry `{target}` must be a non-empty relative path without `..`"
                ));
            }
        }
        for (key, list) in &self.routing.difficulty {
            if !["trivial", "routine", "hard", "architectural"].contains(&key.as_str()) {
                return invalid(format!("routing.difficulty.{key} is not a difficulty"));
            }
            for pick in list.picks() {
                let cli = pick.cli();
                if cli != HUB_ROUTE
                    && !BUILT_IN_CLIS.contains(&cli)
                    && !self.runners.contains_key(cli)
                {
                    return invalid(format!(
                        "routing.difficulty.{key} names unknown runner `{cli}`"
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(text: &str) -> String {
        Config::from_toml(text).unwrap_err().to_string()
    }

    #[test]
    fn an_empty_file_gives_working_defaults() {
        let loaded = Config::from_toml("").unwrap();
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.warnings, Vec::<String>::new());
        assert_eq!(loaded.config.workers(), ["codex", "agy"]);
    }

    #[test]
    fn claude_is_a_worker_only_when_turned_on_and_not_the_hub() {
        let c = Config::from_toml("hub = \"codex\"").unwrap().config;
        assert_eq!(c.workers(), ["agy"]);
        let c = Config::from_toml("hub = \"codex\"\n[runners.claude]\nenabled = true")
            .unwrap()
            .config;
        assert_eq!(c.workers(), ["claude", "agy"]);
    }

    #[test]
    fn documented_routing_syntax_parses() {
        let c = Config::from_toml(
            "[routing.difficulty]\nhard = [{ cli = \"codex\", model = \"m\" }, \"agy\"]\narchitectural = \"hub\"",
        )
        .unwrap()
        .config;
        assert_eq!(
            c.route(Difficulty::Hard)[0],
            RoutePick::Model {
                cli: "codex".into(),
                model: "m".into()
            }
        );
        assert_eq!(
            c.route(Difficulty::Architectural),
            [RoutePick::Cli("hub".into())]
        );
    }

    #[test]
    fn an_org_chart_is_read_and_checked() {
        let org = "[org.cto]\nkind = \"principal\"\nstaff = [\"claude:opus\"]\n\
                   [org.lead]\nkind = \"lead\"\nstaff = [\"codex:mid\"]\nreports_to = \"cto\"\n\
                   [org.sde1]\nkind = \"engineer\"\nstaff = [\"agy:flash\"]\nreports_to = \"lead\"\n";
        let loaded = Config::from_toml(org).unwrap();
        assert_eq!(loaded.config.org.len(), 3);
        assert_eq!(loaded.warnings, Vec::<String>::new());
        let bad = org.replace("agy:flash", "claude:haiku");
        assert!(error(&bad).contains("turn it on"));
    }

    #[test]
    fn autonomy_defaults_to_l1_and_reads_each_kind() {
        let c = Config::from_toml("[charter.autonomy]\ntests = \"L2\"\ndocs = \"L0\"")
            .unwrap()
            .config
            .charter;
        assert_eq!(c.autonomy_of(CardKind::Tests), Autonomy::L2);
        assert_eq!(c.autonomy_of(CardKind::Docs), Autonomy::L0);
        assert_eq!(c.autonomy_of(CardKind::Feature), Autonomy::L1);
        let weekly = Config::from_toml("[charter.weekly_tokens]\ncodex = 5000000")
            .unwrap()
            .config;
        assert_eq!(weekly.charter.weekly_tokens["codex"], 5_000_000);
        assert!(Config::from_toml("[charter.autonomy]\ntests = \"L9\"").is_err());
    }

    #[test]
    fn vendors_are_known_for_built_ins_and_configurable() {
        let c = Config::from_toml(
            "[runners.mine]\ncommand = [\"x\"]\nvendor = \"acme\"\n[runners.other]\ncommand = [\"y\"]",
        )
        .unwrap()
        .config;
        assert_eq!(c.vendor("claude"), "anthropic");
        assert_eq!(c.vendor("codex"), "openai");
        assert_eq!(c.vendor("agy"), "google");
        assert_eq!(c.vendor("mine"), "acme");
        assert_eq!(c.vendor("other"), "other");
        insta::assert_snapshot!(error("[runners.codex]\nvendor = \"acme\""));
    }

    #[test]
    fn unknown_keys_warn_and_do_not_fail() {
        let loaded = Config::from_toml("colour = 1\n[logs]\nfuture = true").unwrap();
        assert_eq!(loaded.warnings.len(), 2, "{:?}", loaded.warnings);
    }

    #[test]
    fn error_messages() {
        insta::assert_snapshot!(error("hub = \"vim\""));
        insta::assert_snapshot!(error("config_version = 9"));
        insta::assert_snapshot!(error("[mcp]\nwait_s = 0"));
        insta::assert_snapshot!(error("[mcp]\nwait_s = 400"));
        insta::assert_snapshot!(error("[permissions]\ndefault = \"full\""));
        insta::assert_snapshot!(error("[runners.codex]\nmax_parallel = 0"));
        insta::assert_snapshot!(error("[runners.mine]\nenabled = true"));
        insta::assert_snapshot!(error("[routing.difficulty]\nroutine = [\"nobody\"]"));
        insta::assert_snapshot!(error("[verify]\nallow = [\"cargo test && ls\"]"));
        assert!(error("hub = ").contains("line 1"));
    }

    #[test]
    fn skills_targets_default_and_validate() {
        let def = Config::from_toml("").unwrap().config;
        assert_eq!(def.skills.targets, [".claude/skills"]);

        let custom = Config::from_toml("[skills]\ntargets = [\"a/b\"]")
            .unwrap()
            .config;
        assert_eq!(custom.skills.targets, ["a/b"]);

        for bad in ["", "/abs", "../up", "a/../b"] {
            let msg = error(&format!("[skills]\ntargets = [{bad:?}]"));
            assert!(msg.contains("skills.targets"), "{bad}: {msg}");
        }
    }
}
