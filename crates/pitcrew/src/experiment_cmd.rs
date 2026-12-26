//! `pitcrew experiment`: write a hypothesis down, then let ordinary work test it.
//!
//! Each experiment is a file in `.pitcrew/experiments/`. Its digest is kept
//! when the first card is assigned, and a file that changed since is ignored:
//! results can't be allowed to change the question.

use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use pitcrew_core::experiment::{Experiment, Metric, Verdict, decide, pairs};
use pitcrew_git::Repo;
use pitcrew_store::Store;
use sha2::{Digest as _, Sha256};

/// Where experiments are kept.
const DIR: &str = ".pitcrew/experiments";

/// An experiment and its name.
#[derive(Debug, Clone)]
pub struct Named {
    /// The file's name.
    pub id: String,
    /// What it says.
    pub experiment: Experiment,
    /// Whether the file changed after the first card was assigned.
    pub edited: bool,
}

fn digest(text: &str) -> String {
    let hash = Sha256::digest(text.replace("\r\n", "\n").as_bytes());
    hash.iter().fold(String::new(), |mut hex, b| {
        // Writing to a String can't fail.
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

fn lock_path(file: &Path) -> PathBuf {
    file.with_extension("digest")
}

/// Every experiment of the project, in name order.
#[must_use]
pub fn all(root: &Path) -> Vec<Named> {
    let mut found: Vec<Named> = fs::read_dir(root.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "toml" {
                return None;
            }
            let text = fs::read_to_string(&path).ok()?;
            Some(Named {
                id: path.file_stem()?.to_string_lossy().into_owned(),
                experiment: toml::from_str(&text).ok()?,
                edited: fs::read_to_string(lock_path(&path))
                    .is_ok_and(|kept| kept.trim() != digest(&text)),
            })
        })
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

/// Names of experiment files that can't be read.
fn unreadable(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "toml"))
        .filter(|path| {
            fs::read_to_string(path)
                .ok()
                .is_none_or(|text| toml::from_str::<Experiment>(&text).is_err())
        })
        .filter_map(|path| Some(path.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

/// Fixes an experiment as it is now, if it isn't already fixed.
pub fn lock(root: &Path, id: &str) -> std::io::Result<()> {
    let file = root.join(DIR).join(format!("{id}.toml"));
    let kept = lock_path(&file);
    if kept.exists() {
        return Ok(());
    }
    fs::write(kept, digest(&fs::read_to_string(file)?))
}

/// `pitcrew experiment new`.
pub fn new(dir: &Path, id: &str, experiment: &Experiment, out: &mut impl Write) -> Result<()> {
    if !pitcrew_core::card::is_valid_id(id) {
        bail!("`{id}` can't be used: use letters, digits, `-` and `_`");
    }
    if !(experiment.min_effect > 0.0 && experiment.min_effect < 1.0) {
        bail!("--min-effect must be between 0 and 1, such as 0.1 for 10%");
    }
    if !(experiment.control_share > 0.0 && experiment.control_share <= 0.5) {
        bail!("--control-share must be above 0 and at most 0.5");
    }
    if experiment.max_pairs < 10 {
        bail!("--max-pairs must be at least 10; fewer can't show anything");
    }
    let repo = Repo::discover(dir)?;
    let file = repo.root().join(DIR).join(format!("{id}.toml"));
    if file.exists() {
        bail!("experiment `{id}` already exists; give the new one another name");
    }
    fs::create_dir_all(repo.root().join(DIR))?;
    fs::write(&file, toml::to_string_pretty(experiment)?)
        .with_context(|| format!("couldn't write {}", file.display()))?;
    writeln!(
        out,
        "wrote {DIR}/{id}.toml; it is fixed once the first card is assigned"
    )?;
    Ok(())
}

/// `pitcrew experiment status`.
pub fn status(dir: &Path, out: &mut impl Write) -> Result<()> {
    let repo = Repo::discover(dir)?;
    let root = repo.root();
    let experiments = all(root);
    let broken = unreadable(root);
    for name in &broken {
        writeln!(out, "{name}: the file isn't valid, so it is ignored")?;
    }
    if experiments.is_empty() && broken.is_empty() {
        writeln!(
            out,
            "no experiments; start one with `pitcrew experiment new`"
        )?;
        return Ok(());
    }
    let db = root.join(".pitcrew/pitcrew.db");
    let entries = if db.exists() {
        Store::open(&db)?.ledger()?
    } else {
        Vec::new()
    };
    for Named {
        id,
        experiment,
        edited,
    } in experiments
    {
        writeln!(out, "{id}: {}", experiment.hypothesis)?;
        if edited {
            writeln!(
                out,
                "  the file changed after cards were assigned, so it is ignored; restore it or \
                 start a new experiment"
            )?;
            continue;
        }
        let diffs = pairs(&entries, &id, experiment.metric);
        // A tokens difference is a log ratio; show it as a share.
        let size = |d: f64| match experiment.metric {
            Metric::Tokens => format!("{:.0}% fewer tokens", (1.0 - (-d).exp()) * 100.0),
            Metric::Passed => format!("{:+.0} points of pass rate", d * 100.0),
        };
        let verdict = match decide(&diffs, &experiment) {
            Verdict::Collecting => "collecting".to_string(),
            Verdict::Better(d) => format!("better: {}", size(d)),
            Verdict::Worse(d) => format!("worse: {}", size(d)),
            Verdict::NoDifference => "no difference worth having".to_string(),
            Verdict::Inconclusive => "inconclusive: the pairs ran out".to_string(),
        };
        writeln!(out, "  {} matched pair(s): {verdict}", diffs.len())?;
    }
    Ok(())
}
