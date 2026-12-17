//! Remembers failures by epic (or by card, when it has none) and keeps the list
//! of areas that have been paused for failing too often.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;

use pitcrew_core::breaker::tripped;

/// One line per failure: area, time in milliseconds, reason.
const EVENTS_FILE: &str = ".pitcrew/breaker.log";
/// One area per line.
const PAUSED_FILE: &str = ".pitcrew/paused-epics";

fn lines(path: &Path) -> io::Result<Vec<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.lines().map(str::to_string).collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn append(path: &Path, line: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

/// The areas that are paused.
pub fn paused(root: &Path) -> io::Result<Vec<String>> {
    lines(&root.join(PAUSED_FILE))
}

/// Whether `area` is paused.
pub fn is_paused(root: &Path, area: &str) -> io::Result<bool> {
    Ok(paused(root)?.iter().any(|a| a == area))
}

/// Records a failure in `area`. Returns true if this one paused the area.
pub fn strike(root: &Path, area: &str, why: &str, now_ms: u64) -> io::Result<bool> {
    let events = root.join(EVENTS_FILE);
    append(
        &events,
        &format!("{area}\t{now_ms}\t{}", why.replace(['\n', '\t'], " ")),
    )?;
    let times: Vec<u64> = lines(&events)?
        .iter()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            (parts.next()? == area)
                .then(|| parts.next()?.parse().ok())
                .flatten()
        })
        .collect();
    if !tripped(&times, now_ms) || is_paused(root, area)? {
        return Ok(false);
    }
    append(&root.join(PAUSED_FILE), area)?;
    Ok(true)
}

/// Lets work in `area` start again, and forgets its failures so far. Returns
/// whether it was paused.
pub fn unpause(root: &Path, area: &str) -> io::Result<bool> {
    let was_paused = is_paused(root, area)?;
    let keep = |path: &Path, drop: &dyn Fn(&str) -> bool| -> io::Result<()> {
        let kept: Vec<String> = lines(path)?.into_iter().filter(|l| !drop(l)).collect();
        if path.exists() {
            fs::write(
                path,
                kept.join("\n") + if kept.is_empty() { "" } else { "\n" },
            )?;
        }
        Ok(())
    };
    keep(&root.join(PAUSED_FILE), &|l| l == area)?;
    keep(&root.join(EVENTS_FILE), &|l| {
        l.split('\t').next() == Some(area)
    })?;
    Ok(was_paused)
}
