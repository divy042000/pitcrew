//! Command-line handlers for `pitcrew preset`.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use pitcrew_git::Repo;

use crate::preset::{self, PresetInfo, SaveReport};

fn presets_home() -> Result<PathBuf> {
    preset::home_dir()
        .ok_or_else(|| anyhow!("could not find where to store presets; set PITCREW_HOME"))
}

fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "(none)".to_string()
    } else {
        items.join(", ")
    }
}

fn write_save_report(report: &SaveReport, out: &mut impl Write) -> Result<()> {
    writeln!(out, "saved:")?;
    for item in &report.saved {
        writeln!(out, "  - {item}")?;
    }
    writeln!(out, "left out:")?;
    for item in &report.left_out {
        writeln!(out, "  - {item}")?;
    }
    Ok(())
}

fn write_preset_info(info: &PresetInfo, out: &mut impl Write) -> Result<()> {
    let yes_no = |present: bool| if present { "yes" } else { "no" };
    writeln!(out, "preset: {}", info.name)?;
    if info.description.is_empty() {
        writeln!(out, "description: (none)")?;
    } else {
        writeln!(out, "description: {}", info.description)?;
    }
    writeln!(
        out,
        "verify commands it allows (they run on your computer without a sandbox):"
    )?;
    if info.verify_allow.is_empty() {
        writeln!(out, "  (none)")?;
    } else {
        for command in &info.verify_allow {
            writeln!(out, "  - {command}")?;
        }
    }
    writeln!(out, "org roles: {}", list_or_none(&info.org_roles))?;
    writeln!(out, "runners: {}", list_or_none(&info.runners))?;
    writeln!(out, "skills: {}", list_or_none(&info.skills))?;
    writeln!(out, "conventions: {}", yes_no(info.has_conventions))?;
    writeln!(out, "charter text: {}", yes_no(info.has_charter_text))?;
    writeln!(
        out,
        "dashboard settings: {}",
        yes_no(info.has_dashboard_settings)
    )?;
    Ok(())
}

/// Saves the project containing `dir` as a named preset.
pub fn preset_save(
    dir: &Path,
    name: &str,
    description: &str,
    force: bool,
    out: &mut impl Write,
) -> Result<()> {
    let home = presets_home()?;
    let repo = Repo::discover(dir)?;
    let report =
        preset::save(repo.root(), &home, name, description, force).map_err(|e| anyhow!("{e}"))?;
    writeln!(out, "saved preset {name} to {}", home.join(name).display())?;
    write_save_report(&report, out)
}

/// Lists all saved presets.
pub fn preset_list(out: &mut impl Write) -> Result<()> {
    let home = presets_home()?;
    let presets = preset::list(&home);
    if presets.is_empty() {
        writeln!(
            out,
            "no presets yet. Save one with: pitcrew preset save <name>"
        )?;
        return Ok(());
    }
    for info in &presets {
        writeln!(
            out,
            "{}  {}  ({} skills, {} verify commands)",
            info.name,
            info.description,
            info.skills.len(),
            info.verify_allow.len()
        )?;
    }
    Ok(())
}

/// Shows the contents summary of a named preset.
pub fn preset_show(name: &str, out: &mut impl Write) -> Result<()> {
    let home = presets_home()?;
    let info = preset::show(&home, name).map_err(|e| anyhow!("{e}"))?;
    write_preset_info(&info, out)
}

/// Deletes a named preset.
pub fn preset_delete(name: &str, out: &mut impl Write) -> Result<()> {
    let home = presets_home()?;
    preset::delete(&home, name).map_err(|e| anyhow!("{e}"))?;
    writeln!(out, "deleted preset {name}")?;
    Ok(())
}
