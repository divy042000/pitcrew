//! `pitcrew calibrate`: what starting a worker costs, and what each model does to
//! the usage meter. Everything is measured from your own runs and stays on your
//! computer unless you share the export yourself.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use pitcrew_core::calibrate::{Overhead, Weight, fit, samples, units};
use pitcrew_core::{LedgerEntry, Permission};
use pitcrew_git::Repo;
use pitcrew_runners::{RunRequest, Runner};
use pitcrew_store::{Store, now_ms};
use tokio::sync::mpsc;

use crate::commands;

/// Where startup costs are kept.
const FILE: &str = ".pitcrew/calibration.json";
/// The empty task used to measure startup.
const PROMPT: &str = "Reply with the single word OK. Do not use any tools.";

/// The startup costs measured in this project.
#[must_use]
pub fn load(root: &Path) -> Vec<Overhead> {
    fs::read_to_string(root.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(root: &Path, all: &[Overhead]) -> Result<()> {
    let path = root.join(FILE);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&path, serde_json::to_vec_pretty(all)?)
        .with_context(|| format!("couldn't write {}", path.display()))
}

fn median<T: Copy + PartialOrd>(mut values: Vec<T>) -> Option<T> {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values.get(values.len() / 2).copied()
}

/// Runs an empty task `runs` times on one worker and records the median cost.
/// This uses a little of your allowance.
pub async fn measure(runner: Arc<dyn Runner>, model: Option<&str>, runs: u32) -> Result<Overhead> {
    let name = runner.name().to_string();
    let version = runner.probe().await.version;
    let (mut tokens, mut meters) = (Vec::new(), Vec::new());
    for _ in 0..runs {
        let dir = std::env::temp_dir().join(format!("pitcrew-calibrate-{}", now_ms()));
        fs::create_dir_all(&dir)?;
        let request = RunRequest {
            prompt: PROMPT.into(),
            cwd: dir.clone(),
            model: model.map(String::from),
            permission: Permission::Edit,
            resume: None,
            timeout: Duration::from_secs(5 * 60),
            commands: Vec::new(),
        };
        let before = runner.meter().await;
        let (events, mut received) = mpsc::channel(64);
        let handle = runner.start(request, events).await?;
        while received.recv().await.is_some() {}
        let outcome = handle.wait().await;
        let _ = fs::remove_dir_all(&dir);
        if let Some((_, message)) = outcome.error {
            bail!("{name} couldn't run the empty task: {message}");
        }
        let used = &outcome.usage;
        tokens.push(
            used.input_tokens.unwrap_or(0)
                + used.output_tokens.unwrap_or(0)
                + used.cache_read_tokens.unwrap_or(0),
        );
        let after = runner.meter().await.or(outcome.meter);
        meters.extend(before.zip(after).map(|(b, a)| (a - b).max(0.0)));
    }
    Ok(Overhead {
        cli: name,
        model: model.map(String::from),
        version,
        tokens: median(tokens).context("no runs were asked for")?,
        meter: median(meters),
        runs,
        at_ms: now_ms(),
    })
}

/// `pitcrew calibrate overhead`.
pub async fn overhead(
    dir: &Path,
    cli: Option<&str>,
    model: Option<&str>,
    runs: u32,
    out: &mut impl Write,
) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let root = repo.root();
    let (_, loaded) = commands::open(root)?;
    let workers: Vec<_> = commands::runners(&loaded.config)
        .into_iter()
        .filter(|r| cli.is_none_or(|c| c == r.name()))
        .collect();
    if workers.is_empty() {
        bail!("no such worker is turned on; see `pitcrew doctor`");
    }
    let mut all = load(root);
    let mut measured = 0;
    for runner in workers {
        let name = runner.name().to_string();
        writeln!(out, "measuring {name}: {runs} empty run(s)")?;
        match measure(runner, model, runs.max(1)).await {
            Ok(found) => {
                let meter = found.meter.map_or_else(
                    || "no meter".to_string(),
                    |m| format!("{:.2}% of the window", m * 100.0),
                );
                writeln!(out, "  {} tokens to start, {meter}", found.tokens)?;
                all.retain(|o| o.cli != found.cli || o.model != found.model);
                all.push(found);
                measured += 1;
                save(root, &all)?;
            }
            Err(e) => writeln!(out, "  skipped: {e}")?,
        }
    }
    if measured == 0 {
        bail!("nothing could be measured");
    }
    Ok(())
}

fn ledger(root: &Path) -> Result<Vec<LedgerEntry>> {
    let db = root.join(".pitcrew/pitcrew.db");
    Ok(if db.exists() {
        Store::open(&db)?.ledger()?
    } else {
        Vec::new()
    })
}

/// Fitted weights by worker, for the workers that have meter readings.
fn weights(entries: &[LedgerEntry]) -> BTreeMap<String, Vec<Weight>> {
    let clis: BTreeSet<&str> = entries.iter().map(|e| e.cli.as_str()).collect();
    clis.into_iter()
        .map(|cli| (cli.to_string(), fit(&samples(entries, cli))))
        .filter(|(_, w)| !w.is_empty())
        .collect()
}

/// `pitcrew calibrate show`.
pub fn show(dir: &Path, out: &mut impl Write) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let root = repo.root();
    let entries = ledger(root)?;
    let starts = load(root);
    writeln!(out, "startup cost (an empty task)")?;
    if starts.is_empty() {
        writeln!(out, "  not measured; run `pitcrew calibrate overhead`")?;
    }
    for o in &starts {
        let model = o.model.as_deref().unwrap_or("default");
        writeln!(out, "  {} {model}: {} tokens", o.cli, o.tokens)?;
    }

    writeln!(
        out,
        "\nshare of the usage window per million input-token units"
    )?;
    let fitted = weights(&entries);
    for (cli, rows) in &fitted {
        let cheapest = rows
            .iter()
            .map(|w| w.per_million)
            .filter(|w| *w > 0.0)
            .fold(f64::INFINITY, f64::min);
        for w in rows {
            let error = w
                .error
                .map_or_else(String::new, |e| format!(" ±{:.2}%", e * 100.0));
            let sure = if w.low_confidence {
                ", low confidence"
            } else {
                ""
            };
            writeln!(
                out,
                "  {cli} {}: {:.2}%{error} ({} samples{sure})",
                w.model,
                w.per_million * 100.0,
                w.samples
            )?;
            if !w.low_confidence && cheapest.is_finite() {
                let relative = w.per_million / cheapest;
                writeln!(
                    out,
                    "    to use it, set [usage.weights] \"{cli}:{}\" = {relative:.2}",
                    w.model
                )?;
            }
        }
    }
    let unmetered: BTreeSet<&str> = entries
        .iter()
        .map(|e| e.cli.as_str())
        .filter(|c| !fitted.contains_key(*c))
        .collect();
    for cli in &unmetered {
        let spent: f64 = entries
            .iter()
            .filter(|e| e.cli == *cli)
            .map(|e| units(&e.usage))
            .sum();
        writeln!(
            out,
            "  {cli}: no meter readings ({spent:.0} units used); its limits are estimated \
             only from limit hits, low confidence"
        )?;
    }
    if entries.is_empty() {
        writeln!(out, "  no attempts yet")?;
    }
    Ok(())
}

/// `pitcrew calibrate export`: the fitted numbers only, with no repository data
/// and no prompts.
pub fn export(dir: &Path, out: &mut impl Write) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let root = repo.root();
    let starts: Vec<_> = load(root)
        .into_iter()
        .map(|o| {
            serde_json::json!({"cli": o.cli, "model": o.model, "version": o.version,
                "startup_tokens": o.tokens, "startup_meter": o.meter, "runs": o.runs})
        })
        .collect();
    let data = serde_json::json!({
        "weights": weights(&ledger(root)?),
        "startup": starts,
    });
    writeln!(out, "{}", serde_json::to_string_pretty(&data)?)?;
    Ok(())
}
