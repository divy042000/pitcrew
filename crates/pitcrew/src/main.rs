//! The `pitcrew` command-line program.

use std::io::Write as _;
use std::path::PathBuf;

use clap::{CommandFactory as _, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use pitcrew::bench;
use pitcrew::calibrate_cmd;
use pitcrew::commands;
use pitcrew::dashboard::Dashboard;
use pitcrew::experiment_cmd;
use pitcrew::harness;
use pitcrew::preset_cmd;
use pitcrew_core::experiment::{Experiment, Metric};
use pitcrew_core::{Config, TaskCard};

#[derive(Parser)]
#[command(version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Do a goal with all your CLIs: one plans, they build in parallel, another
    /// reviews, and the result is merged.
    Run(RunArgs),
    /// Set up pitcrew in this repository.
    Init {
        /// The CLI you will talk to.
        #[arg(long, value_parser = ["claude", "codex", "agy"])]
        hub: Option<String>,
        /// Allow background work: low-risk tasks that use allowance that would
        /// otherwise go unused. Off unless you ask for it.
        #[arg(long)]
        background: bool,
    },
    /// Check git, the configuration and each CLI.
    Doctor,
    /// List jobs.
    Status,
    /// Show how each worker has done: pass rate and tokens per accepted task.
    Stats,
    /// Run the benchmark tasks and compare workers, with and without pitcrew.
    Bench {
        #[command(subcommand)]
        action: BenchAction,
    },
    /// Test a hypothesis on real work, against a small control group.
    Experiment {
        #[command(subcommand)]
        action: ExperimentAction,
    },
    /// Measure what a worker costs to start and what each model uses.
    Calibrate {
        #[command(subcommand)]
        action: CalibrateAction,
    },
    /// List changes waiting for your approval.
    Inbox,
    /// Merge one job's change into your branch.
    Apply {
        /// The job id.
        job: String,
    },
    /// Take a merged change back out of your branch with a new commit.
    Undo {
        /// The job id.
        job: String,
    },
    /// What needs you, and what happened lately.
    Digest {
        /// How far back to look.
        #[arg(long, default_value_t = 24)]
        hours: u64,
    },
    /// Stop new jobs from starting.
    Pause,
    /// Let jobs start again.
    Resume,
    /// Show which kinds of work have earned the right to merge by themselves.
    Autonomy,
    /// Mark a merged change as wrong, which counts against its kind of work.
    Flag {
        /// The job id.
        job: String,
        /// What was wrong.
        reason: String,
    },
    /// Let an epic that failed too often start work again.
    Unpause {
        /// The epic, or the card, that was paused.
        epic: String,
    },
    /// Show the project on a local web page.
    Dashboard {
        /// Port on 127.0.0.1; 0 picks a free one.
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Don't open the page in your browser.
        #[arg(long)]
        no_open: bool,
        /// Also serve the CLIs' own terminals at /terminal. Anyone with the
        /// page's address can then type into them.
        #[arg(long)]
        terminals: bool,
    },
    /// Try pitcrew: give one real card to Antigravity and watch it on the dashboard.
    Demo {
        /// A model id for the worker (agy's own default if left out).
        #[arg(long)]
        model: Option<String>,
        /// Don't open the dashboard in your browser.
        #[arg(long)]
        no_open: bool,
        /// Where to make the demo project (a new folder under your temporary folder if left out).
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// Print the run log as JSON lines.
    Logs {
        /// Only this card.
        #[arg(long)]
        card: Option<String>,
        /// Only this job.
        #[arg(long)]
        job: Option<String>,
    },
    /// Write the shared conventions into CLAUDE.md, AGENTS.md and GEMINI.md.
    SyncInstructions {
        /// Create instruction files that don't exist yet.
        #[arg(long)]
        create: bool,
    },
    /// Manage project skills in `.pitcrew/brain/skills`.
    Skills {
        #[command(subcommand)]
        action: SkillsAction,
    },
    /// Approve what agents may do on their own.
    Charter {
        #[command(subcommand)]
        action: CharterAction,
    },
    /// Work with `pitcrew.toml`.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Save, list and reuse your setup as a named preset.
    Preset {
        #[command(subcommand)]
        action: PresetAction,
    },
    /// Remove the worktrees of finished jobs.
    Gc {
        /// Keep those that ended within this many days.
        #[arg(long, default_value_t = 7)]
        days: u64,
    },
    /// Serve tools over MCP: the hub's by default, a worker's with `--role worker`.
    Mcp {
        /// Who is connecting.
        #[arg(long, value_parser = ["hub", "worker"], default_value = "hub")]
        role: String,
    },
    /// A stand-in notifier used by tests: appends the event it was sent to a file.
    #[command(hide = true)]
    FakeNotify {
        /// The file to append to.
        file: PathBuf,
    },
    /// A stand-in worker used by tests.
    #[command(hide = true)]
    FakeWorker {
        /// Create this file in the folder the request names.
        #[arg(long)]
        write: Option<String>,
        /// Write the value of this environment variable to `who.txt`.
        #[arg(long)]
        who: Option<String>,
    },
    /// Print the JSON Schema of a pitcrew file format.
    Schema {
        /// Which format.
        what: Format,
    },
    /// Print shell completions.
    Completions {
        /// Which shell.
        shell: Shell,
    },
}

// Each is a switch of its own.
#[allow(clippy::struct_excessive_bools)]
#[derive(clap::Args)]
struct RunArgs {
    /// What you want done.
    #[arg(required = true)]
    goal: Vec<String>,
    /// The CLI that plans (your hub if left out).
    #[arg(long, value_name = "CLI")]
    plan_with: Option<String>,
    /// Only these CLIs, separated by commas (all that are signed in if left out).
    #[arg(long, value_delimiter = ',', value_name = "CLI")]
    with: Vec<String>,
    /// A model for one CLI, as `agy=model-id`. Can be repeated.
    #[arg(long, value_name = "CLI=MODEL")]
    model: Vec<String>,
    /// Merge high-risk changes too, without asking.
    #[arg(long, short)]
    yes: bool,
    /// Don't have another CLI review each change.
    #[arg(long)]
    no_review: bool,
    /// Show the plan and stop.
    #[arg(long)]
    plan_only: bool,
    /// Let the CLIs run anything, with no permission checks or sandbox.
    #[arg(long)]
    full: bool,
}

#[derive(Subcommand)]
enum BenchAction {
    /// Run the tasks. Each run uses your allowance.
    Run {
        /// Folder of tasks (`bench/tasks` if left out).
        #[arg(long)]
        tasks: Option<PathBuf>,
        /// Only these tasks.
        #[arg(long = "task")]
        only: Vec<String>,
        /// Only these workers.
        #[arg(long = "cli")]
        clis: Vec<String>,
        /// `solo` or `pitcrew` (both if left out).
        #[arg(long = "arm")]
        arms: Vec<String>,
        /// A model id.
        #[arg(long)]
        model: Option<String>,
        /// Times each task runs.
        #[arg(long, default_value_t = 1)]
        runs: u32,
    },
}

#[derive(Subcommand)]
enum ExperimentAction {
    /// Write a hypothesis down before there is any data for it.
    New {
        /// A short name.
        id: String,
        /// What you expect to happen.
        #[arg(long)]
        hypothesis: String,
        /// Compare `tokens` per card, or whether cards `passed`.
        #[arg(long, default_value = "tokens", value_parser = ["tokens", "passed"])]
        metric: String,
        /// The smallest difference worth knowing about.
        #[arg(long, default_value_t = 0.1)]
        min_effect: f64,
        /// The share of eligible cards done without the context bundle.
        #[arg(long, default_value_t = 0.1)]
        control_share: f64,
        /// Give up after this many matched pairs.
        #[arg(long, default_value_t = 200)]
        max_pairs: usize,
    },
    /// Where each experiment stands.
    Status,
}

#[derive(Subcommand)]
enum CalibrateAction {
    /// Run an empty task on each worker and record what it costs. Uses a little allowance.
    Overhead {
        /// Only this worker.
        #[arg(long)]
        cli: Option<String>,
        /// A model id.
        #[arg(long)]
        model: Option<String>,
        /// Runs to take the median of.
        #[arg(long, default_value_t = 3)]
        runs: u32,
    },
    /// Show startup costs and the fitted weights.
    Show,
    /// Print the fitted numbers as JSON, to share if you choose to.
    Export,
}

#[derive(Subcommand)]
enum CharterAction {
    /// Approve the charter as it is now.
    Approve,
    /// Say whether the charter is approved.
    Status,
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Check the file and explain any problem.
    Check,
}

#[derive(Subcommand)]
enum PresetAction {
    /// Save the current project's reusable setup as a preset.
    Save {
        /// Preset name.
        name: String,
        /// Short description of the preset.
        #[arg(long, default_value = "")]
        description: String,
        /// Replace an existing preset with the same name.
        #[arg(long)]
        force: bool,
    },
    /// List saved presets.
    List,
    /// Show what a preset contains.
    Show {
        /// Preset name.
        name: String,
    },
    /// Apply a preset to this project.
    Apply {
        /// Preset name.
        name: String,
        /// Overwrite an existing `pitcrew.toml` (kept as `pitcrew.toml.bak`) and existing files.
        #[arg(long)]
        replace: bool,
        /// Actually write changes; otherwise only preview what would happen.
        #[arg(long)]
        yes: bool,
    },
    /// Delete a saved preset.
    Delete {
        /// Preset name.
        name: String,
    },
}

#[derive(Subcommand)]
enum SkillsAction {
    /// List skills in the brain.
    List,
    /// Add or update a skill from a markdown file.
    Add {
        /// Skill name.
        name: String,
        /// Path to the SKILL.md file.
        file: PathBuf,
    },
    /// Remove a skill from the brain.
    Remove {
        /// Skill name.
        name: String,
    },
    /// Sync brain skills into the configured target folders.
    Sync,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    /// A task card.
    Card,
    /// `pitcrew.toml`.
    Config,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let dir = std::env::current_dir()?;
    let mut out = std::io::stdout();
    match cli.command {
        Command::Init { hub, background } => {
            let background = background || commands::ask_background(&dir);
            commands::init(&dir, hub.as_deref(), background, &mut out)?;
        }
        Command::Run(args) => run_goal(&dir, args, &mut out).await?,
        Command::Doctor => commands::doctor(&dir, &mut out).await?,
        Command::Status => commands::status(&dir, &mut out)?,
        Command::Stats => commands::stats(&dir, &mut out)?,
        Command::Dashboard {
            port,
            no_open,
            terminals,
        } => dashboard(dir, port, no_open, terminals, &mut out).await?,
        Command::Demo {
            model,
            no_open,
            dir,
        } => {
            let options = pitcrew::demo::DemoOptions {
                model,
                open_browser: !no_open,
                keep_open: true,
            };
            pitcrew::demo::command(dir, &options, &mut out).await?;
        }
        Command::Autonomy => commands::autonomy(&dir, &mut out)?,
        Command::Flag { job, reason } => commands::flag(&dir, &job, &reason, &mut out)?,
        Command::Unpause { epic } => commands::unpause(&dir, &epic, &mut out)?,
        Command::Pause => commands::set_paused(&dir, true, &mut out)?,
        Command::Resume => commands::set_paused(&dir, false, &mut out)?,
        Command::Bench { action } => bench_run(&dir, action, &mut out).await?,
        Command::Experiment { action } => experiment(&dir, action, &mut out)?,
        Command::Calibrate { action } => calibrate(&dir, action, &mut out).await?,
        Command::Inbox => commands::inbox(&dir, &mut out)?,
        Command::Apply { job } => commands::apply(&dir, &job, &mut out).await?,
        Command::FakeNotify { file } => commands::fake_notify(&file)?,
        Command::Undo { job } => commands::undo(&dir, &job, &mut out)?,
        Command::Digest { hours } => commands::digest(&dir, hours, &mut out)?,
        Command::Logs { card, job } => commands::logs(&dir, card, job.as_deref(), &mut out)?,
        Command::SyncInstructions { create } => {
            commands::sync_instructions(&dir, create, &mut out)?;
        }
        Command::Skills { action } => match action {
            SkillsAction::List => commands::skills_list(&dir, &mut out)?,
            SkillsAction::Add { name, file } => commands::skills_add(&dir, &name, &file, &mut out)?,
            SkillsAction::Remove { name } => commands::skills_remove(&dir, &name, &mut out)?,
            SkillsAction::Sync => commands::skills_sync(&dir, &mut out)?,
        },
        Command::Charter { action } => match action {
            CharterAction::Approve => commands::charter_approve(&dir, &mut out)?,
            CharterAction::Status => commands::charter_status(&dir, &mut out)?,
        },
        Command::Config {
            action: ConfigAction::Check,
        } => {
            commands::config_check(&dir, &mut out)?;
        }
        Command::Preset { action } => match action {
            PresetAction::Save {
                name,
                description,
                force,
            } => preset_cmd::preset_save(&dir, &name, &description, force, &mut out)?,
            PresetAction::List => preset_cmd::preset_list(&mut out)?,
            PresetAction::Show { name } => preset_cmd::preset_show(&name, &mut out)?,
            PresetAction::Apply { name, replace, yes } => {
                preset_cmd::preset_apply(&dir, &name, replace, yes, &mut out)?;
            }
            PresetAction::Delete { name } => preset_cmd::preset_delete(&name, &mut out)?,
        },
        Command::Gc { days } => commands::gc(&dir, days, &mut out)?,
        Command::Mcp { role } if role == "worker" => commands::mcp_worker(&dir).await?,
        Command::Mcp { .. } => commands::mcp(&dir).await?,
        Command::FakeWorker { write, who } => {
            commands::fake_worker(
                write.as_deref(),
                who.as_deref(),
                std::io::stdin().lock(),
                &mut out,
            )?;
        }
        Command::Schema { what } => {
            let schema = match what {
                Format::Card => schemars::schema_for!(TaskCard),
                Format::Config => schemars::schema_for!(Config),
            };
            writeln!(out, "{}", serde_json::to_string_pretty(&schema)?)?;
        }
        Command::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "pitcrew", &mut out);
        }
    }
    Ok(())
}

async fn calibrate(
    dir: &std::path::Path,
    action: CalibrateAction,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    match action {
        CalibrateAction::Overhead { cli, model, runs } => {
            calibrate_cmd::overhead(dir, cli.as_deref(), model.as_deref(), runs, out).await
        }
        CalibrateAction::Show => calibrate_cmd::show(dir, out),
        CalibrateAction::Export => calibrate_cmd::export(dir, out),
    }
}

async fn bench_run(
    dir: &std::path::Path,
    action: BenchAction,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    let BenchAction::Run {
        tasks,
        only,
        clis,
        arms,
        model,
        runs,
    } = action;
    let options = bench::Options { model, runs, arms };
    bench::command(dir, tasks.as_deref(), &clis, &only, &options, out).await
}

fn experiment(
    dir: &std::path::Path,
    action: ExperimentAction,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    match action {
        ExperimentAction::New {
            id,
            hypothesis,
            metric,
            min_effect,
            control_share,
            max_pairs,
        } => {
            let metric = if metric == "passed" {
                Metric::Passed
            } else {
                Metric::Tokens
            };
            let experiment = Experiment {
                hypothesis,
                metric,
                min_effect,
                control_share,
                max_pairs,
            };
            experiment_cmd::new(dir, &id, &experiment, out)
        }
        ExperimentAction::Status => experiment_cmd::status(dir, out),
    }
}

async fn dashboard(
    dir: PathBuf,
    port: u16,
    no_open: bool,
    terminals: bool,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    let dashboard = Dashboard::bind_with(dir, port, terminals).await?;
    writeln!(out, "open {}\nstop it with Ctrl-C", dashboard.url())?;
    if terminals {
        let page = dashboard.url().replace("/?", "/terminal?");
        writeln!(out, "terminals: {page}")?;
    }
    if !no_open {
        commands::open_in_browser(dashboard.url());
    }
    dashboard.serve().await?;
    Ok(())
}

async fn run_goal(
    dir: &std::path::Path,
    args: RunArgs,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    let mut models = std::collections::BTreeMap::new();
    for pair in &args.model {
        let Some((cli, model)) = pair.split_once('=') else {
            anyhow::bail!("--model takes CLI=MODEL, such as agy=gemini-4-hydrogen-low");
        };
        models.insert(cli.to_string(), model.to_string());
    }
    let options = harness::Options {
        planner: args.plan_with,
        with: args.with,
        models,
        yes: args.yes,
        no_review: args.no_review,
        plan_only: args.plan_only,
        full: args.full,
    };
    harness::command(dir, &args.goal.join(" "), &options, out).await
}
