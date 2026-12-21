//! Named, reusable presets of project setup copied out of a project without
//! machine-specific runner details, history, or credentials.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use toml_edit::DocumentMut;

const PRESET_VERSION: u32 = 1;
const MAX_NAME_LEN: usize = 40;
const MANIFEST_FILE: &str = "preset.json";
const CONFIG_FILE: &str = "pitcrew.toml";
const DASHBOARD_FILE: &str = "dashboard.json";
const CONVENTIONS_REL: &str = "brain/conventions.md";
const CHARTER_REL: &str = "brain/charter.md";
const STRIPPED_RUNNER_KEYS: [&str; 3] = ["path", "env", "command"];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Metadata and contents summary for a saved preset.
#[derive(Debug, Clone, Serialize)]
pub struct PresetInfo {
    /// Preset name (matches its folder name).
    pub name: String,
    /// Description recorded when the preset was saved.
    pub description: String,
    /// Names of skills stored in the preset, sorted alphabetically.
    pub skills: Vec<String>,
    /// Whether `brain/conventions.md` is included in the preset.
    pub has_conventions: bool,
    /// Whether `brain/charter.md` is included in the preset.
    pub has_charter_text: bool,
    /// Whether `dashboard.json` is included in the preset.
    pub has_dashboard_settings: bool,
    /// Allowed verification commands listed under `[verify] allow`.
    pub verify_allow: Vec<String>,
    /// Role names defined under `[org.*]`, sorted alphabetically.
    pub org_roles: Vec<String>,
    /// Runner names defined under `[runners.*]`, sorted alphabetically.
    pub runners: Vec<String>,
}

/// Human-readable summary of what [`save`] copied and what it left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SaveReport {
    /// Items copied into the preset folder.
    pub saved: Vec<String>,
    /// Items deliberately excluded from the preset, with reasons.
    pub left_out: Vec<String>,
}

/// One file or skill folder planned by [`plan_apply`] or carried out by [`apply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlannedWrite {
    /// Destination path relative to the project root, using forward slashes.
    pub path: String,
    /// Action taken for this path: `create`, `replace` or `keep`.
    pub action: String,
}

/// Plan returned by [`plan_apply`] and [`apply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplyPlan {
    /// Planned writes (and kept items) relative to the project root.
    pub writes: Vec<PlannedWrite>,
    /// Verification commands listed under `[verify] allow` in the preset.
    pub verify_allow: Vec<String>,
    /// Names of skills included in the preset, sorted alphabetically.
    pub skills: Vec<String>,
    /// Warnings and follow-up steps for the founder.
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PresetManifest {
    version: u32,
    name: String,
    description: String,
}

/// Returns the default presets folder: `presets` inside the pitcrew config folder.
///
/// The config folder is `$PITCREW_HOME` if set and non-empty, else on Windows
/// `%APPDATA%\pitcrew`, else `$XDG_CONFIG_HOME/pitcrew`, else `$HOME/.config/pitcrew`.
/// Returns `None` if none of those environment variables are set and non-empty.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    let non_empty = |key| std::env::var_os(key).filter(|v| !v.is_empty());
    let config_dir = if let Some(dir) = non_empty("PITCREW_HOME") {
        PathBuf::from(dir)
    } else if cfg!(windows) {
        PathBuf::from(non_empty("APPDATA")?).join("pitcrew")
    } else if let Some(dir) = non_empty("XDG_CONFIG_HOME") {
        PathBuf::from(dir).join("pitcrew")
    } else {
        PathBuf::from(non_empty("HOME")?)
            .join(".config")
            .join("pitcrew")
    };
    Some(config_dir.join("presets"))
}

/// Checks that `name` is a valid preset name.
///
/// A valid name is 1 to 40 characters of ASCII letters, digits, `-` and `_`,
/// and must start with an ASCII letter or digit.
pub fn valid_name(name: &str) -> Result<(), String> {
    let allowed = "use 1 to 40 ASCII letters, digits, `-` or `_`, starting with a letter or digit";
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_NAME_LEN {
        return Err(format!("preset name `{name}` is invalid; {allowed}"));
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(format!("preset name `{name}` is invalid; {allowed}"));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
    {
        return Err(format!("preset name `{name}` is invalid; {allowed}"));
    }
    Ok(())
}

/// Saves a reusable preset from the project at `root` into `presets_home/<name>`.
///
/// Copies a sanitised `pitcrew.toml` (stripping `path`, `env` and `command` from
/// every `[runners.<name>]` table while preserving comments), skills found by
/// `pitcrew_brain::skills::list`, `.pitcrew/brain/conventions.md`,
/// `.pitcrew/brain/charter.md`, and `.pitcrew/dashboard.json` when present.
/// Symlinks are skipped and never followed.
///
/// Refuses invalid names and existing presets unless `force` is `true`, in which
/// case the new preset is built in a sibling temporary directory and moved into
/// place so a failure leaves the previous preset intact.
pub fn save(
    root: &Path,
    presets_home: &Path,
    name: &str,
    description: &str,
    force: bool,
) -> Result<SaveReport, String> {
    valid_name(name)?;

    let dest = presets_home.join(name);
    if path_exists_no_follow(&dest) && !force {
        return Err(format!(
            "preset `{name}` already exists; use `force` to replace it"
        ));
    }

    let config_path = root.join(CONFIG_FILE);
    let config_meta = fs::symlink_metadata(&config_path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            format!("{CONFIG_FILE} is missing in {}", root.display())
        } else {
            format!("could not inspect {}: {e}", config_path.display())
        }
    })?;
    if config_meta.file_type().is_symlink() {
        return Err(format!(
            "{} is a symlink and will not be followed",
            config_path.display()
        ));
    }
    let raw_toml = fs::read_to_string(&config_path)
        .map_err(|e| format!("could not read {}: {e}", config_path.display()))?;
    pitcrew_core::Config::from_toml(&raw_toml).map_err(|e| {
        format!("{CONFIG_FILE} is not valid, so it cannot be saved as a preset: {e}")
    })?;
    let (sanitised_toml, stripped_keys) = sanitise_toml(&raw_toml)?;

    fs::create_dir_all(presets_home)
        .map_err(|e| format!("could not create {}: {e}", presets_home.display()))?;

    let stage = unique_sibling_path(presets_home, name, "tmp");
    let stage_result = populate_stage(root, &stage, name, description, &sanitised_toml);
    let saved = match stage_result {
        Ok(saved) => saved,
        Err(err) => {
            remove_path_best_effort(&stage);
            return Err(err);
        }
    };

    if let Err(err) = replace_dir(&stage, &dest, presets_home, name, force) {
        remove_path_best_effort(&stage);
        return Err(err);
    }

    let runner_line = if stripped_keys.is_empty() {
        "runner paths, environment settings and commands (machine-specific, or a program to run)"
            .to_string()
    } else {
        format!(
            "runner paths, environment settings and commands (machine-specific, or a program to run; removed: {})",
            stripped_keys.join(", ")
        )
    };
    let left_out = vec![
        runner_line,
        "cards, decisions, notes and job history (project-specific state and history)".to_string(),
        "sign-ins and tokens (never read)".to_string(),
    ];

    Ok(SaveReport { saved, left_out })
}

/// Lists all valid presets inside `presets_home`, sorted by name.
///
/// Folders that lack a valid `preset.json` (or are symlinks) are ignored.
#[must_use]
pub fn list(presets_home: &Path) -> Vec<PresetInfo> {
    let Ok(entries) = fs::read_dir(presets_home) else {
        return Vec::new();
    };

    let mut presets = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if valid_name(&name).is_err() {
            continue;
        }
        if let Ok(info) = load_preset(&entry.path(), &name) {
            presets.push(info);
        }
    }

    presets.sort_by(|a, b| a.name.cmp(&b.name));
    presets
}

/// Loads metadata and contents summary for the named preset in `presets_home`.
pub fn show(presets_home: &Path, name: &str) -> Result<PresetInfo, String> {
    valid_name(name)?;
    let dir = presets_home.join(name);
    let meta = fs::symlink_metadata(&dir).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            format!("preset `{name}` does not exist")
        } else {
            format!("could not inspect preset `{name}`: {e}")
        }
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("preset `{name}` does not exist"));
    }
    load_preset(&dir, name)
}

/// Deletes the named preset folder inside `presets_home`.
///
/// Refuses invalid names so a path such as `..` can never escape `presets_home`.
pub fn delete(presets_home: &Path, name: &str) -> Result<(), String> {
    valid_name(name)?;
    let dir = presets_home.join(name);
    let meta = fs::symlink_metadata(&dir).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            format!("preset `{name}` does not exist")
        } else {
            format!("could not inspect preset `{name}`: {e}")
        }
    })?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "preset `{name}` is a symlink and will not be deleted"
        ));
    }
    if !meta.is_dir() {
        return Err(format!("preset `{name}` is not a folder"));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("could not delete preset `{name}`: {e}"))
}

/// Computes what [`apply`] would do to the project at `root` without modifying disk.
///
/// Validates `name`, ensures the preset exists and its `pitcrew.toml` parses with
/// `pitcrew_core::Config::from_toml`, rejects unsafe preset entry names (containing
/// `..` or absolute paths), skips symlinks, and refuses to overwrite an existing
/// `pitcrew.toml` unless `replace` is `true`.
pub fn plan_apply(
    root: &Path,
    presets_home: &Path,
    name: &str,
    replace: bool,
) -> Result<ApplyPlan, String> {
    Ok(prepare_apply(root, presets_home, name, replace)?.plan)
}

/// Applies the named preset from `presets_home` to the project at `root`.
///
/// Writes `pitcrew.toml` (backing up an existing file to `pitcrew.toml.bak` when
/// `replace` is `true`), copies skills to `.pitcrew/brain/skills/<skill>/`,
/// `brain/conventions.md` and `brain/charter.md` to `.pitcrew/brain/`, and
/// `dashboard.json` to `.pitcrew/dashboard.json`. Existing skills and optional
/// files are kept unless `replace` is `true`.
///
/// Never creates, changes or deletes `.pitcrew/charter.approved`, never reads
/// CLI logins or credentials, and skips symlinks. Each file is written via a
/// temporary file in the same folder and renamed into place; if anything fails
/// after `pitcrew.toml` was replaced, `pitcrew.toml.bak` is restored.
pub fn apply(
    root: &Path,
    presets_home: &Path,
    name: &str,
    replace: bool,
) -> Result<ApplyPlan, String> {
    let prepared = prepare_apply(root, presets_home, name, replace)?;
    fs::create_dir_all(root).map_err(|e| format!("could not create {}: {e}", root.display()))?;

    let root_config = root.join(CONFIG_FILE);
    let bak_config = root.join(format!("{CONFIG_FILE}.bak"));
    let tmp_config = unique_sibling_path(root, CONFIG_FILE, "tmp");
    if let Err(err) = fs::write(&tmp_config, prepared.raw_toml.as_bytes()) {
        remove_path_best_effort(&tmp_config);
        return Err(format!("could not write {}: {err}", tmp_config.display()));
    }

    if prepared.replace_config {
        if let Err(err) = fs::rename(&root_config, &bak_config) {
            remove_path_best_effort(&tmp_config);
            return Err(format!(
                "could not back up {} to {}: {err}",
                root_config.display(),
                bak_config.display()
            ));
        }
        if let Err(err) = fs::rename(&tmp_config, &root_config) {
            let _ = fs::rename(&bak_config, &root_config);
            remove_path_best_effort(&tmp_config);
            return Err(format!(
                "could not replace {}: {err}",
                root_config.display()
            ));
        }
    } else if let Err(err) = fs::rename(&tmp_config, &root_config) {
        remove_path_best_effort(&tmp_config);
        return Err(format!("could not write {}: {err}", root_config.display()));
    }

    if let Err(err) = apply_extras(root, &prepared, replace) {
        if prepared.replace_config {
            let _ = fs::rename(&bak_config, &root_config);
        }
        return Err(err);
    }

    Ok(prepared.plan)
}

fn sanitise_toml(raw: &str) -> Result<(String, Vec<String>), String> {
    let mut doc: DocumentMut = raw
        .parse()
        .map_err(|e| format!("{CONFIG_FILE} could not be parsed: {e}"))?;
    let mut stripped = Vec::new();

    if let Some(runners) = doc.get_mut("runners").and_then(|v| v.as_table_like_mut()) {
        for (runner_name, item) in runners.iter_mut() {
            let runner_name = runner_name.get().to_string();
            if let Some(table) = item.as_table_like_mut() {
                for key in STRIPPED_RUNNER_KEYS {
                    if table.remove(key).is_some() {
                        stripped.push(format!("runners.{runner_name}.{key}"));
                    }
                }
            }
        }
    }

    Ok((doc.to_string(), stripped))
}

fn populate_stage(
    root: &Path,
    stage: &Path,
    name: &str,
    description: &str,
    sanitised_toml: &str,
) -> Result<Vec<String>, String> {
    fs::create_dir(stage).map_err(|e| format!("could not create {}: {e}", stage.display()))?;

    let mut saved = Vec::new();
    let config_dst = stage.join(CONFIG_FILE);
    fs::write(&config_dst, sanitised_toml)
        .map_err(|e| format!("could not write {}: {e}", config_dst.display()))?;
    saved.push(format!("{CONFIG_FILE} (sanitised)"));

    let pitcrew_dir = root.join(".pitcrew");
    let brain_dir = pitcrew_dir.join("brain");

    for skill in pitcrew_brain::skills::list(&brain_dir) {
        let src = brain_dir.join("skills").join(&skill.name);
        let dst = stage.join("skills").join(&skill.name);
        if copy_dir_no_symlinks(&src, &dst)? {
            saved.push(format!("skills/{}", skill.name));
        }
    }

    if copy_file_if_regular(
        &brain_dir.join("conventions.md"),
        &stage.join(CONVENTIONS_REL),
    )? {
        saved.push(CONVENTIONS_REL.to_string());
    }
    if copy_file_if_regular(&brain_dir.join("charter.md"), &stage.join(CHARTER_REL))? {
        saved.push(CHARTER_REL.to_string());
    }
    if copy_file_if_regular(
        &pitcrew_dir.join(DASHBOARD_FILE),
        &stage.join(DASHBOARD_FILE),
    )? {
        saved.push(DASHBOARD_FILE.to_string());
    }

    let manifest = PresetManifest {
        version: PRESET_VERSION,
        name: name.to_string(),
        description: description.to_string(),
    };
    let mut manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("could not serialize {MANIFEST_FILE}: {e}"))?;
    manifest_json.push('\n');
    let manifest_dst = stage.join(MANIFEST_FILE);
    fs::write(&manifest_dst, manifest_json)
        .map_err(|e| format!("could not write {}: {e}", manifest_dst.display()))?;

    Ok(saved)
}

fn replace_dir(
    stage: &Path,
    dest: &Path,
    presets_home: &Path,
    name: &str,
    force: bool,
) -> Result<(), String> {
    if !path_exists_no_follow(dest) {
        return fs::rename(stage, dest).map_err(|e| format!("could not save preset `{name}`: {e}"));
    }
    if !force {
        return Err(format!(
            "preset `{name}` already exists; use `force` to replace it"
        ));
    }

    let backup = unique_sibling_path(presets_home, name, "bak");
    fs::rename(dest, &backup)
        .map_err(|e| format!("could not replace existing preset `{name}`: {e}"))?;
    if let Err(err) = fs::rename(stage, dest) {
        let _ = fs::rename(&backup, dest);
        return Err(format!("could not save preset `{name}`: {err}"));
    }
    remove_path_best_effort(&backup);
    Ok(())
}

fn load_preset(dir: &Path, expected_name: &str) -> Result<PresetInfo, String> {
    let manifest_path = dir.join(MANIFEST_FILE);
    if !is_regular_file(&manifest_path) {
        return Err(format!(
            "preset `{expected_name}` is missing a valid {MANIFEST_FILE}"
        ));
    }
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("could not read {}: {e}", manifest_path.display()))?;
    let manifest: PresetManifest = serde_json::from_str(&text)
        .map_err(|e| format!("preset `{expected_name}` has an invalid {MANIFEST_FILE}: {e}"))?;
    if manifest.version != PRESET_VERSION {
        return Err(format!(
            "preset `{expected_name}` has unsupported version {} (expected {PRESET_VERSION})",
            manifest.version
        ));
    }
    if manifest.name != expected_name {
        return Err(format!(
            "preset folder `{expected_name}` does not match manifest name `{}`",
            manifest.name
        ));
    }

    let skills = pitcrew_brain::skills::list(dir)
        .into_iter()
        .map(|s| s.name)
        .collect();
    let has_conventions = is_regular_file(&dir.join(CONVENTIONS_REL));
    let has_charter_text = is_regular_file(&dir.join(CHARTER_REL));
    let has_dashboard_settings = is_regular_file(&dir.join(DASHBOARD_FILE));
    let (verify_allow, org_roles, runners) = read_config_summary(&dir.join(CONFIG_FILE));

    Ok(PresetInfo {
        name: manifest.name,
        description: manifest.description,
        skills,
        has_conventions,
        has_charter_text,
        has_dashboard_settings,
        verify_allow,
        org_roles,
        runners,
    })
}

fn read_config_summary(path: &Path) -> (Vec<String>, Vec<String>, Vec<String>) {
    if !is_regular_file(path) {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let Ok(text) = fs::read_to_string(path) else {
        return (Vec::new(), Vec::new(), Vec::new());
    };
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return (Vec::new(), Vec::new(), Vec::new());
    };

    let verify_allow = doc
        .get("verify")
        .and_then(|v| v.as_table_like())
        .and_then(|t| t.get("allow"))
        .and_then(|a| a.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let mut org_roles: Vec<String> = doc
        .get("org")
        .and_then(|v| v.as_table_like())
        .map(|t| {
            t.iter()
                .filter(|(_, item)| item.is_table_like())
                .map(|(k, _)| k.to_string())
                .collect()
        })
        .unwrap_or_default();
    org_roles.sort();

    let mut runners: Vec<String> = doc
        .get("runners")
        .and_then(|v| v.as_table_like())
        .map(|t| {
            t.iter()
                .filter(|(_, item)| item.is_table_like())
                .map(|(k, _)| k.to_string())
                .collect()
        })
        .unwrap_or_default();
    runners.sort();

    (verify_allow, org_roles, runners)
}

fn copy_dir_no_symlinks(src: &Path, dst: &Path) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("could not inspect {}: {e}", src.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(dst).map_err(|e| format!("could not create {}: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("could not read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("could not read entry in {}: {e}", src.display()))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("could not inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let child_src = entry.path();
        let child_dst = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_no_symlinks(&child_src, &child_dst)?;
        } else if file_type.is_file() {
            fs::copy(&child_src, &child_dst).map_err(|e| {
                format!(
                    "could not copy {} to {}: {e}",
                    child_src.display(),
                    child_dst.display()
                )
            })?;
        }
    }
    Ok(true)
}

fn copy_file_if_regular(src: &Path, dst: &Path) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("could not inspect {}: {e}", src.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(false);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    fs::copy(src, dst)
        .map_err(|e| format!("could not copy {} to {}: {e}", src.display(), dst.display()))?;
    Ok(true)
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
}

fn path_exists_no_follow(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn unique_sibling_path(presets_home: &Path, name: &str, suffix: &str) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    presets_home.join(format!(".{name}.{}.{seq}.{suffix}", std::process::id()))
}

fn remove_path_best_effort(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

struct PreparedApply {
    plan: ApplyPlan,
    preset_dir: PathBuf,
    raw_toml: String,
    replace_config: bool,
    skills_to_apply: Vec<String>,
    optional_files: Vec<PlannedOptionalFile>,
}

struct PlannedOptionalFile {
    src_rel: &'static str,
    dst_rel: &'static str,
    dst_parents: &'static [&'static str],
    action: &'static str,
}

fn prepare_apply(
    root: &Path,
    presets_home: &Path,
    name: &str,
    replace: bool,
) -> Result<PreparedApply, String> {
    valid_name(name)?;

    let preset_dir = presets_home.join(name);
    let dir_meta = fs::symlink_metadata(&preset_dir).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            format!("preset `{name}` does not exist")
        } else {
            format!("could not inspect preset `{name}`: {e}")
        }
    })?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return Err(format!("preset `{name}` does not exist"));
    }

    load_preset(&preset_dir, name)?;
    let (raw_toml, verify_allow, has_runners) = load_preset_config(&preset_dir, name)?;
    let (config_action, replace_config) = plan_config_action(root, replace)?;

    let skills = collect_preset_skills(&preset_dir)?;
    let (opt_writes, optional_files) = plan_optional_files(root, &preset_dir, replace)?;

    let has_brain_writes =
        !skills.is_empty() || optional_files.iter().any(|f| f.dst_parents.len() >= 2);
    if has_brain_writes {
        check_no_symlink_ancestors(root, &[".pitcrew", "brain"])?;
    } else if !optional_files.is_empty() {
        check_no_symlink_ancestors(root, &[".pitcrew"])?;
    }
    if !skills.is_empty() {
        check_no_symlink_ancestors(root, &[".pitcrew", "brain", "skills"])?;
    }

    let mut writes = vec![PlannedWrite {
        path: CONFIG_FILE.to_string(),
        action: config_action.to_string(),
    }];

    let mut skills_to_apply = Vec::new();
    for skill in &skills {
        let dst = root
            .join(".pitcrew")
            .join("brain")
            .join("skills")
            .join(skill);
        let action = plan_item_action(&dst, replace)?;
        if action != "keep" {
            skills_to_apply.push(skill.clone());
        }
        writes.push(PlannedWrite {
            path: format!(".pitcrew/brain/skills/{skill}"),
            action: action.to_string(),
        });
    }
    writes.extend(opt_writes);

    Ok(PreparedApply {
        plan: ApplyPlan {
            writes,
            verify_allow,
            skills,
            notes: apply_notes(has_runners),
        },
        preset_dir,
        raw_toml,
        replace_config,
        skills_to_apply,
        optional_files,
    })
}

fn load_preset_config(
    preset_dir: &Path,
    name: &str,
) -> Result<(String, Vec<String>, bool), String> {
    let preset_config_path = preset_dir.join(CONFIG_FILE);
    let config_meta = fs::symlink_metadata(&preset_config_path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            format!("preset `{name}` is missing {CONFIG_FILE}")
        } else {
            format!("could not inspect {}: {e}", preset_config_path.display())
        }
    })?;
    if config_meta.file_type().is_symlink() {
        return Err(format!(
            "preset `{name}` has a symlink {CONFIG_FILE} and will not be followed"
        ));
    }
    if !config_meta.is_file() {
        return Err(format!("preset `{name}` has a non-file {CONFIG_FILE}"));
    }
    let raw_toml = fs::read_to_string(&preset_config_path)
        .map_err(|e| format!("could not read {}: {e}", preset_config_path.display()))?;
    let loaded = pitcrew_core::Config::from_toml(&raw_toml)
        .map_err(|e| format!("preset `{name}` has an invalid {CONFIG_FILE}: {e}"))?;
    let has_runners = !loaded.config.runners.is_empty();
    Ok((raw_toml, loaded.config.verify.allow, has_runners))
}

fn plan_config_action(root: &Path, replace: bool) -> Result<(&'static str, bool), String> {
    let root_config_path = root.join(CONFIG_FILE);
    match fs::symlink_metadata(&root_config_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(("create", false)),
        Err(e) => Err(format!(
            "could not inspect {}: {e}",
            root_config_path.display()
        )),
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "{} is a symlink and will not be followed",
            root_config_path.display()
        )),
        Ok(meta) if !meta.is_file() => Err(format!(
            "{} exists and is not a regular file",
            root_config_path.display()
        )),
        Ok(_) if !replace => Err(format!(
            "{CONFIG_FILE} already exists in {}; pass `--replace` to overwrite it (the old file will be kept as {CONFIG_FILE}.bak)",
            root.display()
        )),
        Ok(_) => Ok(("replace", true)),
    }
}

fn plan_item_action(dst: &Path, replace: bool) -> Result<&'static str, String> {
    match fs::symlink_metadata(dst) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok("create"),
        Err(e) => Err(format!("could not inspect {}: {e}", dst.display())),
        Ok(_) if !replace => Ok("keep"),
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "{} is a symlink and will not be followed",
            dst.display()
        )),
        Ok(_) => Ok("replace"),
    }
}

fn plan_optional_files(
    root: &Path,
    preset_dir: &Path,
    replace: bool,
) -> Result<(Vec<PlannedWrite>, Vec<PlannedOptionalFile>), String> {
    let brain_not_symlink = !is_symlink(&preset_dir.join("brain"));
    let optional_specs: [(bool, &'static str, &'static str, &'static [&'static str]); 3] = [
        (
            brain_not_symlink && is_regular_file(&preset_dir.join(CONVENTIONS_REL)),
            CONVENTIONS_REL,
            ".pitcrew/brain/conventions.md",
            &[".pitcrew", "brain"],
        ),
        (
            brain_not_symlink && is_regular_file(&preset_dir.join(CHARTER_REL)),
            CHARTER_REL,
            ".pitcrew/brain/charter.md",
            &[".pitcrew", "brain"],
        ),
        (
            is_regular_file(&preset_dir.join(DASHBOARD_FILE)),
            DASHBOARD_FILE,
            ".pitcrew/dashboard.json",
            &[".pitcrew"],
        ),
    ];

    let mut writes = Vec::new();
    let mut optional_files = Vec::new();
    for (present, src_rel, dst_rel, dst_parents) in optional_specs {
        if !present {
            continue;
        }
        let action = plan_item_action(&root.join(dst_rel), replace)?;
        writes.push(PlannedWrite {
            path: dst_rel.to_string(),
            action: action.to_string(),
        });
        optional_files.push(PlannedOptionalFile {
            src_rel,
            dst_rel,
            dst_parents,
            action,
        });
    }
    Ok((writes, optional_files))
}

fn apply_notes(has_runners: bool) -> Vec<String> {
    let mut notes = vec![
        "Verification commands in `[verify] allow` will run on this computer without a sandbox."
            .to_string(),
        "The new pitcrew.toml cancels the existing charter approval; run `pitcrew charter approve` again."
            .to_string(),
    ];
    if has_runners {
        notes.push(
            "Runner paths and environment settings are not part of a preset and must be set per machine."
                .to_string(),
        );
    }
    notes
}

fn apply_extras(root: &Path, prepared: &PreparedApply, replace: bool) -> Result<(), String> {
    if !prepared.skills_to_apply.is_empty() {
        let skills_root = ensure_dir_no_symlinks(root, &[".pitcrew", "brain", "skills"])?;
        for skill in &prepared.skills_to_apply {
            let src = prepared.preset_dir.join("skills").join(skill);
            let dst = skills_root.join(skill);
            let stage = unique_sibling_path(&skills_root, skill, "tmp");
            if let Err(err) = copy_dir_no_symlinks_atomic(&src, &stage) {
                remove_path_best_effort(&stage);
                return Err(err);
            }
            if let Err(err) = install_dir_atomic(&stage, &dst, &skills_root, skill, replace) {
                remove_path_best_effort(&stage);
                return Err(err);
            }
        }
    }

    for opt in &prepared.optional_files {
        if opt.action == "keep" {
            continue;
        }
        ensure_dir_no_symlinks(root, opt.dst_parents)?;
        let src = prepared.preset_dir.join(opt.src_rel);
        let dst = root.join(opt.dst_rel);
        copy_file_if_regular_atomic(&src, &dst)?;
    }

    Ok(())
}

fn collect_preset_skills(preset_dir: &Path) -> Result<Vec<String>, String> {
    let skills_dir = preset_dir.join("skills");
    let meta = match fs::symlink_metadata(&skills_dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("could not inspect {}: {e}", skills_dir.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(Vec::new());
    }

    let entries = fs::read_dir(&skills_dir)
        .map_err(|e| format!("could not read {}: {e}", skills_dir.display()))?;
    let mut skills = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| format!("could not read entry in {}: {e}", skills_dir.display()))?;
        let name = validate_entry_name(&entry.file_name(), "skills")?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("could not inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        validate_dir_entries_recursive(&entry.path(), &format!("skills/{name}"))?;
        skills.push(name);
    }

    skills.sort();
    Ok(skills)
}

fn validate_dir_entries_recursive(dir: &Path, context: &str) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("could not read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("could not read entry in {}: {e}", dir.display()))?;
        let name = validate_entry_name(&entry.file_name(), context)?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("could not inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            validate_dir_entries_recursive(&entry.path(), &format!("{context}/{name}"))?;
        }
    }
    Ok(())
}

fn validate_entry_name(name: &OsStr, context: &str) -> Result<String, String> {
    let Some(s) = name.to_str() else {
        return Err(format!(
            "preset entry in `{context}` has a non-UTF-8 name and is rejected"
        ));
    };
    if s.is_empty() || s == "." || s.contains("..") || s.contains('/') || s.contains('\\') {
        return Err(format!(
            "preset entry `{s}` in `{context}` is rejected (must not contain `..` or path separators)"
        ));
    }
    let path = Path::new(s);
    if path.is_absolute() {
        return Err(format!(
            "preset entry `{s}` in `{context}` is rejected (must not be absolute)"
        ));
    }
    let mut components = path.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(s.to_string()),
        _ => Err(format!(
            "preset entry `{s}` in `{context}` is rejected (must be a single normal path segment)"
        )),
    }
}

fn check_no_symlink_ancestors(root: &Path, rel_parts: &[&str]) -> Result<(), String> {
    let mut cur = root.to_path_buf();
    for part in rel_parts {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a symlink and will not be followed",
                    cur.display()
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(format!("{} exists and is not a folder", cur.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(format!("could not inspect {}: {e}", cur.display())),
        }
    }
    Ok(())
}

fn ensure_dir_no_symlinks(root: &Path, rel_parts: &[&str]) -> Result<PathBuf, String> {
    let mut cur = root.to_path_buf();
    for part in rel_parts {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "{} is a symlink and will not be followed",
                    cur.display()
                ));
            }
            Ok(meta) if !meta.is_dir() => {
                return Err(format!("{} exists and is not a folder", cur.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)
                    .map_err(|e| format!("could not create {}: {e}", cur.display()))?;
            }
            Err(e) => return Err(format!("could not inspect {}: {e}", cur.display())),
        }
    }
    Ok(cur)
}

fn copy_dir_no_symlinks_atomic(src: &Path, dst: &Path) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("could not inspect {}: {e}", src.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(dst).map_err(|e| format!("could not create {}: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("could not read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("could not read entry in {}: {e}", src.display()))?;
        let name = validate_entry_name(&entry.file_name(), &src.display().to_string())?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("could not inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let child_src = entry.path();
        let child_dst = dst.join(name);
        if file_type.is_dir() {
            copy_dir_no_symlinks_atomic(&child_src, &child_dst)?;
        } else if file_type.is_file() {
            let contents = fs::read(&child_src)
                .map_err(|e| format!("could not read {}: {e}", child_src.display()))?;
            write_file_atomic(&child_dst, &contents)?;
        }
    }
    Ok(true)
}

fn copy_file_if_regular_atomic(src: &Path, dst: &Path) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(src) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("could not inspect {}: {e}", src.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(false);
    }
    let contents = fs::read(src).map_err(|e| format!("could not read {}: {e}", src.display()))?;
    write_file_atomic(dst, &contents)?;
    Ok(true)
}

fn write_file_atomic(dst: &Path, contents: &[u8]) -> Result<(), String> {
    let parent = dst
        .parent()
        .ok_or_else(|| format!("destination {} has no parent folder", dst.display()))?;
    let file_name = dst.file_name().and_then(OsStr::to_str).unwrap_or("file");
    let tmp = unique_sibling_path(parent, file_name, "tmp");
    if let Err(err) = fs::write(&tmp, contents) {
        remove_path_best_effort(&tmp);
        return Err(format!("could not write {}: {err}", tmp.display()));
    }
    if let Err(err) = fs::rename(&tmp, dst) {
        remove_path_best_effort(&tmp);
        return Err(format!("could not replace {}: {err}", dst.display()));
    }
    Ok(())
}

fn install_dir_atomic(
    stage: &Path,
    dest: &Path,
    parent: &Path,
    name: &str,
    replace: bool,
) -> Result<(), String> {
    if !path_exists_no_follow(dest) {
        return fs::rename(stage, dest)
            .map_err(|e| format!("could not install skill `{name}`: {e}"));
    }
    if !replace {
        return Err(format!("skill `{name}` already exists"));
    }

    let backup = unique_sibling_path(parent, name, "bak");
    fs::rename(dest, &backup)
        .map_err(|e| format!("could not replace existing skill `{name}`: {e}"))?;
    if let Err(err) = fs::rename(stage, dest) {
        let _ = fs::rename(&backup, dest);
        return Err(format!("could not install skill `{name}`: {err}"));
    }
    remove_path_best_effort(&backup);
    Ok(())
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_TOML: &str = "\
# project config comment
config_version = 1
hub = \"claude\" # hub comment

[verify]
allow = [\"cargo test\", \"cargo clippy\"] # verify comment

[org.svp]
kind = \"principal\"
staff = [\"claude:opus\"]

[org.lead]
kind = \"lead\"
staff = [\"codex:mid\"]

[org.eng]
kind = \"engineer\"
staff = [\"codex:low\"]

[runners.codex]
max_parallel = 4 # keep this
path = \"/usr/local/bin/codex\"
command = [\"codex\", \"--danger\"]
env = { HOME = \"/home/alice/.codex\" }

[runners.custom]
max_parallel = 2
command = [\"my-cli\"]
[runners.custom.env]
CUSTOM_DIR = \"/opt/custom\"
";

    fn write_file(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn setup_project(root: &Path) {
        write_file(&root.join("pitcrew.toml"), SAMPLE_TOML);
        write_file(
            &root.join(".pitcrew/brain/skills/rust-check/SKILL.md"),
            "---\nname: rust-check\ndescription: Run Rust checks.\n---\n# Body\n",
        );
        write_file(
            &root.join(".pitcrew/brain/skills/rust-check/extra/helper.txt"),
            "helper contents\n",
        );
        write_file(
            &root.join(".pitcrew/brain/skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: Alpha skill.\n---\n# Alpha\n",
        );
        write_file(
            &root.join(".pitcrew/brain/conventions.md"),
            "# Conventions\nUse rustfmt.\n",
        );
        write_file(
            &root.join(".pitcrew/brain/charter.md"),
            "# Charter\nAlways review.\n",
        );
        write_file(
            &root.join(".pitcrew/dashboard.json"),
            "{\"theme\":\"dark\"}\n",
        );
        // Project-specific state that must never be copied.
        write_file(&root.join(".pitcrew/cards/C-1.json"), "{\"id\":\"C-1\"}");
        write_file(&root.join(".pitcrew/decisions.json"), "[]");
        write_file(&root.join(".pitcrew/brain/notes.md"), "private note");
        write_file(&root.join(".pitcrew/jobs/J-1.json"), "{}");
    }

    #[test]
    fn valid_name_rules() {
        for ok in ["a", "Z", "0", "my-preset_1", &"a".repeat(40)] {
            assert_eq!(valid_name(ok), Ok(()), "{ok:?}");
        }
        for bad in [
            "",
            &"a".repeat(41),
            "-start",
            "_start",
            ".hidden",
            "..",
            "a/b",
            "a\\b",
            "a..b",
            "has space",
            "café",
        ] {
            let err = valid_name(bad).unwrap_err();
            assert!(err.contains("1 to 40"), "{bad:?}: {err}");
            assert!(err.contains("ASCII"), "{bad:?}: {err}");
        }
    }

    #[test]
    fn save_sanitises_toml_keeps_comments_and_copies_only_reusable_files() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        setup_project(project.path());

        let report = save(
            project.path(),
            home.path(),
            "rust-team",
            "Rust setup",
            false,
        )
        .unwrap();
        let preset_dir = home.path().join("rust-team");

        let saved_toml = fs::read_to_string(preset_dir.join("pitcrew.toml")).unwrap();
        let parsed: DocumentMut = saved_toml.parse().unwrap();

        // Comments survive.
        assert!(
            saved_toml.contains("# project config comment"),
            "{saved_toml}"
        );
        assert!(saved_toml.contains("# hub comment"), "{saved_toml}");
        assert!(saved_toml.contains("# verify comment"), "{saved_toml}");
        assert!(saved_toml.contains("# keep this"), "{saved_toml}");

        // Runner path, env and command are stripped; max_parallel and verify list remain.
        for runner in ["codex", "custom"] {
            let table = parsed["runners"][runner].as_table_like().unwrap();
            assert!(
                table.get("path").is_none(),
                "{runner} kept path: {saved_toml}"
            );
            assert!(
                table.get("env").is_none(),
                "{runner} kept env: {saved_toml}"
            );
            assert!(
                table.get("command").is_none(),
                "{runner} kept command: {saved_toml}"
            );
        }
        assert_eq!(
            parsed["runners"]["codex"]["max_parallel"].as_integer(),
            Some(4)
        );
        assert_eq!(
            parsed["runners"]["custom"]["max_parallel"].as_integer(),
            Some(2)
        );
        let verify: Vec<_> = parsed["verify"]["allow"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert_eq!(verify, vec!["cargo test", "cargo clippy"]);

        // Skills, extra skill files, conventions, charter and dashboard settings are copied.
        assert!(preset_dir.join("skills/alpha/SKILL.md").is_file());
        assert!(preset_dir.join("skills/rust-check/SKILL.md").is_file());
        assert_eq!(
            fs::read_to_string(preset_dir.join("skills/rust-check/extra/helper.txt")).unwrap(),
            "helper contents\n"
        );
        assert_eq!(
            fs::read_to_string(preset_dir.join("brain/conventions.md")).unwrap(),
            "# Conventions\nUse rustfmt.\n"
        );
        assert_eq!(
            fs::read_to_string(preset_dir.join("brain/charter.md")).unwrap(),
            "# Charter\nAlways review.\n"
        );
        assert_eq!(
            fs::read_to_string(preset_dir.join("dashboard.json")).unwrap(),
            "{\"theme\":\"dark\"}\n"
        );

        // Cards, decisions, notes and job history are not copied.
        assert!(!preset_dir.join("cards").exists());
        assert!(!preset_dir.join("brain/cards").exists());
        assert!(!preset_dir.join("decisions.json").exists());
        assert!(!preset_dir.join("brain/notes.md").exists());
        assert!(!preset_dir.join("notes.md").exists());
        assert!(!preset_dir.join("jobs").exists());

        // Manifest written with version 1.
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(preset_dir.join("preset.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["name"], "rust-team");
        assert_eq!(manifest["description"], "Rust setup");

        // Report explains what was saved and left out.
        assert!(report.saved.iter().any(|s| s.contains("pitcrew.toml")));
        let left_out = report.left_out.join("\n").to_ascii_lowercase();
        assert!(left_out.contains("path"), "{left_out}");
        assert!(left_out.contains("environment"), "{left_out}");
        assert!(left_out.contains("command"), "{left_out}");
        assert!(left_out.contains("cards"), "{left_out}");
        assert!(left_out.contains("decisions"), "{left_out}");
        assert!(left_out.contains("notes"), "{left_out}");
        assert!(left_out.contains("job history"), "{left_out}");
        assert!(left_out.contains("sign-ins"), "{left_out}");
        assert!(left_out.contains("tokens"), "{left_out}");
    }

    #[test]
    fn list_and_show_report_contents_and_ignore_invalid_folders() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        setup_project(project.path());

        save(project.path(), home.path(), "zeta", "Second", false).unwrap();
        save(project.path(), home.path(), "beta", "First", false).unwrap();

        // Folders without a valid preset.json are ignored.
        fs::create_dir_all(home.path().join("no-manifest")).unwrap();
        write_file(&home.path().join("bad-json/preset.json"), "{broken");
        write_file(
            &home.path().join("wrong-version/preset.json"),
            r#"{"version":2,"name":"wrong-version","description":"x"}"#,
        );
        write_file(
            &home.path().join("wrong-name/preset.json"),
            r#"{"version":1,"name":"other","description":"x"}"#,
        );

        let listed = list(home.path());
        let names: Vec<_> = listed.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["beta", "zeta"]);

        let info = show(home.path(), "beta").unwrap();
        assert_eq!(info.name, "beta");
        assert_eq!(info.description, "First");
        assert_eq!(info.skills, vec!["alpha", "rust-check"]);
        assert!(info.has_conventions);
        assert!(info.has_charter_text);
        assert!(info.has_dashboard_settings);
        assert_eq!(info.verify_allow, vec!["cargo test", "cargo clippy"]);
        assert_eq!(info.org_roles, vec!["eng", "lead", "svp"]);
        assert_eq!(info.runners, vec!["codex", "custom"]);

        assert!(show(home.path(), "missing").is_err());
    }

    #[test]
    fn existing_preset_refused_without_force_and_replaced_with_force() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        setup_project(project.path());

        save(project.path(), home.path(), "team", "old desc", false).unwrap();
        let err = save(project.path(), home.path(), "team", "new desc", false).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(show(home.path(), "team").unwrap().description, "old desc");

        // Replace with a minimal project so old files disappear cleanly.
        let other = tempfile::tempdir().unwrap();
        write_file(
            &other.path().join("pitcrew.toml"),
            "config_version = 1\nhub = \"codex\"\n",
        );
        save(other.path(), home.path(), "team", "new desc", true).unwrap();

        let info = show(home.path(), "team").unwrap();
        assert_eq!(info.description, "new desc");
        assert_eq!(info.skills, Vec::<String>::new());
        assert!(!info.has_conventions);
        assert!(!info.has_charter_text);
        assert!(!info.has_dashboard_settings);
        assert!(!home.path().join("team/skills/alpha").exists());

        // Failing force-save leaves the existing preset intact.
        let broken = tempfile::tempdir().unwrap();
        write_file(&broken.path().join("pitcrew.toml"), "not = [valid");
        assert!(save(broken.path(), home.path(), "team", "broken", true).is_err());
        assert_eq!(show(home.path(), "team").unwrap().description, "new desc");
    }

    #[test]
    fn missing_or_invalid_toml_fails_clearly() {
        let empty = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let err = save(empty.path(), home.path(), "p", "", false).unwrap_err();
        assert!(err.contains("missing"), "{err}");

        write_file(&empty.path().join("pitcrew.toml"), "[broken");
        let err = save(empty.path(), home.path(), "p", "", false).unwrap_err();
        assert!(
            err.starts_with("pitcrew.toml is not valid, so it cannot be saved as a preset:"),
            "{err}"
        );
    }

    #[test]
    fn save_refuses_invalid_config_and_leaves_presets_folder_untouched() {
        let invalid = tempfile::tempdir().unwrap();
        let presets_root = tempfile::tempdir().unwrap();
        let presets_home = presets_root.path().join("presets");
        let no_engineer_toml = "\
config_version = 1
hub = \"claude\"

[org.svp]
kind = \"principal\"
staff = [\"claude:opus\"]
";
        write_file(&invalid.path().join("pitcrew.toml"), no_engineer_toml);

        let err = save(invalid.path(), &presets_home, "bad", "desc", false).unwrap_err();
        assert!(
            err.starts_with("pitcrew.toml is not valid, so it cannot be saved as a preset:"),
            "{err}"
        );
        assert!(!presets_home.exists());
    }

    #[test]
    fn save_force_with_invalid_config_leaves_existing_preset_unchanged() {
        let valid = tempfile::tempdir().unwrap();
        let invalid = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        setup_project(valid.path());

        save(valid.path(), home.path(), "team", "original", false).unwrap();
        let preset_dir = home.path().join("team");
        let orig_manifest = fs::read_to_string(preset_dir.join("preset.json")).unwrap();
        let orig_toml = fs::read_to_string(preset_dir.join("pitcrew.toml")).unwrap();

        let no_engineer_toml = "\
config_version = 1
hub = \"codex\"

[org.lead]
kind = \"lead\"
staff = [\"codex:mid\"]
";
        write_file(&invalid.path().join("pitcrew.toml"), no_engineer_toml);

        let err = save(invalid.path(), home.path(), "team", "replacement", true).unwrap_err();
        assert!(
            err.starts_with("pitcrew.toml is not valid, so it cannot be saved as a preset:"),
            "{err}"
        );

        let entries: Vec<_> = fs::read_dir(home.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("team")]);
        assert_eq!(
            fs::read_to_string(preset_dir.join("preset.json")).unwrap(),
            orig_manifest
        );
        assert_eq!(
            fs::read_to_string(preset_dir.join("pitcrew.toml")).unwrap(),
            orig_toml
        );
    }

    #[test]
    fn save_accepts_valid_toml() {
        let valid = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        write_file(&valid.path().join("pitcrew.toml"), VALID_PRESET_TOML);

        save(valid.path(), home.path(), "good", "Valid setup", false).unwrap();
        let info = show(home.path(), "good").unwrap();
        assert_eq!(info.name, "good");
        assert_eq!(info.description, "Valid setup");
        assert!(home.path().join("good").join("pitcrew.toml").is_file());
    }

    #[test]
    fn bad_names_refused_and_delete_removes_folder() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        setup_project(project.path());

        for bad in ["..", "a/b", "../escape", "a\\b", "", "-bad"] {
            assert!(
                save(project.path(), home.path(), bad, "", false).is_err(),
                "{bad:?}"
            );
            assert!(show(home.path(), bad).is_err(), "{bad:?}");
            assert!(delete(home.path(), bad).is_err(), "{bad:?}");
        }

        save(project.path(), home.path(), "to-delete", "bye", false).unwrap();
        assert!(home.path().join("to-delete").is_dir());

        delete(home.path(), "to-delete").unwrap();
        assert!(!home.path().join("to-delete").exists());
        assert!(delete(home.path(), "to-delete").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_skipped_when_copying() {
        use std::os::unix::fs::symlink;

        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        setup_project(project.path());

        let secret = outside.path().join("secret.txt");
        write_file(&secret, "top secret");

        symlink(
            &secret,
            project
                .path()
                .join(".pitcrew/brain/skills/rust-check/linked.txt"),
        )
        .unwrap();
        symlink(
            outside.path(),
            project
                .path()
                .join(".pitcrew/brain/skills/rust-check/linked-dir"),
        )
        .unwrap();
        fs::remove_file(project.path().join(".pitcrew/brain/conventions.md")).unwrap();
        symlink(
            &secret,
            project.path().join(".pitcrew/brain/conventions.md"),
        )
        .unwrap();

        save(project.path(), home.path(), "no-links", "", false).unwrap();
        let dir = home.path().join("no-links");
        assert!(!dir.join("skills/rust-check/linked.txt").exists());
        assert!(!dir.join("skills/rust-check/linked-dir").exists());
        assert!(!dir.join("brain/conventions.md").exists());
    }

    const VALID_PRESET_TOML: &str = "\
config_version = 1
hub = \"claude\"

[verify]
allow = [\"cargo test\", \"cargo clippy\"]

[org.svp]
kind = \"principal\"
staff = [\"claude:opus\"]

[org.lead]
kind = \"lead\"
staff = [\"codex:mid\"]
reports_to = \"svp\"

[org.sde1]
kind = \"engineer\"
staff = [\"agy:flash\"]
reports_to = \"lead\"

[runners.codex]
max_parallel = 4
path = \"/usr/local/bin/codex\"
env = { HOME = \"/home/alice/.codex\" }
";

    fn setup_apply_project(root: &Path) {
        setup_project(root);
        write_file(&root.join("pitcrew.toml"), VALID_PRESET_TOML);
    }

    #[test]
    fn plan_apply_writes_nothing() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "starter", "Starter", false).unwrap();

        let plan = plan_apply(target.path(), home.path(), "starter", false).unwrap();
        assert_eq!(fs::read_dir(target.path()).unwrap().count(), 0);

        assert_eq!(plan.verify_allow, vec!["cargo test", "cargo clippy"]);
        assert_eq!(plan.skills, vec!["alpha", "rust-check"]);
        assert_eq!(
            plan.writes,
            vec![
                PlannedWrite {
                    path: "pitcrew.toml".to_string(),
                    action: "create".to_string(),
                },
                PlannedWrite {
                    path: ".pitcrew/brain/skills/alpha".to_string(),
                    action: "create".to_string(),
                },
                PlannedWrite {
                    path: ".pitcrew/brain/skills/rust-check".to_string(),
                    action: "create".to_string(),
                },
                PlannedWrite {
                    path: ".pitcrew/brain/conventions.md".to_string(),
                    action: "create".to_string(),
                },
                PlannedWrite {
                    path: ".pitcrew/brain/charter.md".to_string(),
                    action: "create".to_string(),
                },
                PlannedWrite {
                    path: ".pitcrew/dashboard.json".to_string(),
                    action: "create".to_string(),
                },
            ]
        );
        let notes = plan.notes.join("\n").to_ascii_lowercase();
        assert!(notes.contains("without a sandbox"), "{notes}");
        assert!(notes.contains("pitcrew charter approve"), "{notes}");
        assert!(notes.contains("runner paths"), "{notes}");
        assert!(notes.contains("environment settings"), "{notes}");
    }

    #[test]
    fn plan_apply_omits_runner_note_when_no_runners() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        write_file(
            &source.path().join("pitcrew.toml"),
            "config_version = 1\nhub = \"claude\"\n",
        );
        save(source.path(), home.path(), "minimal", "No runners", false).unwrap();

        let plan = plan_apply(target.path(), home.path(), "minimal", false).unwrap();
        let notes = plan.notes.join("\n").to_ascii_lowercase();
        assert!(notes.contains("without a sandbox"), "{notes}");
        assert!(notes.contains("pitcrew charter approve"), "{notes}");
        assert!(!notes.contains("runner paths"), "{notes}");
    }

    #[test]
    fn apply_into_empty_project_creates_everything_and_toml_loads() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "starter", "Starter", false).unwrap();

        let plan = apply(target.path(), home.path(), "starter", false).unwrap();
        assert!(plan.writes.iter().all(|w| w.action == "create"));

        let applied_toml = fs::read_to_string(target.path().join("pitcrew.toml")).unwrap();
        let loaded = pitcrew_core::Config::from_toml(&applied_toml).unwrap();
        assert_eq!(
            loaded.config.verify.allow,
            vec!["cargo test", "cargo clippy"]
        );
        assert!(
            target
                .path()
                .join(".pitcrew/brain/skills/alpha/SKILL.md")
                .is_file()
        );
        assert_eq!(
            fs::read_to_string(
                target
                    .path()
                    .join(".pitcrew/brain/skills/rust-check/extra/helper.txt")
            )
            .unwrap(),
            "helper contents\n"
        );
        assert_eq!(
            fs::read_to_string(target.path().join(".pitcrew/brain/conventions.md")).unwrap(),
            "# Conventions\nUse rustfmt.\n"
        );
        assert_eq!(
            fs::read_to_string(target.path().join(".pitcrew/brain/charter.md")).unwrap(),
            "# Charter\nAlways review.\n"
        );
        assert_eq!(
            fs::read_to_string(target.path().join(".pitcrew/dashboard.json")).unwrap(),
            "{\"theme\":\"dark\"}\n"
        );
        assert!(!target.path().join(".pitcrew/charter.approved").exists());
    }

    #[test]
    fn apply_onto_existing_toml_refused_without_replace_and_backs_up_with_replace() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "starter", "Starter", false).unwrap();

        let old_toml = "config_version = 1\nhub = \"codex\"\n";
        write_file(&target.path().join("pitcrew.toml"), old_toml);
        write_file(&target.path().join("pitcrew.toml.bak"), "stale backup");

        let err = plan_apply(target.path(), home.path(), "starter", false).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert!(err.contains("--replace"), "{err}");
        assert!(err.contains("pitcrew.toml.bak"), "{err}");

        let err = apply(target.path(), home.path(), "starter", false).unwrap_err();
        assert!(err.contains("--replace"), "{err}");
        assert_eq!(
            fs::read_to_string(target.path().join("pitcrew.toml")).unwrap(),
            old_toml
        );
        assert_eq!(
            fs::read_to_string(target.path().join("pitcrew.toml.bak")).unwrap(),
            "stale backup"
        );

        let plan = apply(target.path(), home.path(), "starter", true).unwrap();
        assert_eq!(plan.writes[0].action, "replace");
        assert_eq!(
            fs::read_to_string(target.path().join("pitcrew.toml.bak")).unwrap(),
            old_toml
        );
        let new_toml = fs::read_to_string(target.path().join("pitcrew.toml")).unwrap();
        assert!(new_toml.contains("hub = \"claude\""), "{new_toml}");
    }

    #[test]
    fn existing_skills_and_conventions_kept_without_replace_and_replaced_with_it() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "starter", "Starter", false).unwrap();

        write_file(
            &target.path().join(".pitcrew/brain/skills/alpha/SKILL.md"),
            "existing alpha\n",
        );
        write_file(
            &target.path().join(".pitcrew/brain/skills/alpha/local.txt"),
            "keep me\n",
        );
        write_file(
            &target.path().join(".pitcrew/brain/conventions.md"),
            "local conventions\n",
        );

        let plan = apply(target.path(), home.path(), "starter", false).unwrap();
        let action_of = |path: &str| {
            plan.writes
                .iter()
                .find(|w| w.path == path)
                .map(|w| w.action.as_str())
        };
        assert_eq!(action_of(".pitcrew/brain/skills/alpha"), Some("keep"));
        assert_eq!(
            action_of(".pitcrew/brain/skills/rust-check"),
            Some("create")
        );
        assert_eq!(action_of(".pitcrew/brain/conventions.md"), Some("keep"));
        assert_eq!(action_of(".pitcrew/brain/charter.md"), Some("create"));

        assert_eq!(
            fs::read_to_string(target.path().join(".pitcrew/brain/skills/alpha/SKILL.md")).unwrap(),
            "existing alpha\n"
        );
        assert_eq!(
            fs::read_to_string(target.path().join(".pitcrew/brain/conventions.md")).unwrap(),
            "local conventions\n"
        );

        let plan = apply(target.path(), home.path(), "starter", true).unwrap();
        let action_of = |path: &str| {
            plan.writes
                .iter()
                .find(|w| w.path == path)
                .map(|w| w.action.as_str())
        };
        assert_eq!(action_of(".pitcrew/brain/skills/alpha"), Some("replace"));
        assert_eq!(action_of(".pitcrew/brain/conventions.md"), Some("replace"));

        assert!(
            fs::read_to_string(target.path().join(".pitcrew/brain/skills/alpha/SKILL.md"))
                .unwrap()
                .contains("Alpha skill.")
        );
        assert!(
            !target
                .path()
                .join(".pitcrew/brain/skills/alpha/local.txt")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(target.path().join(".pitcrew/brain/conventions.md")).unwrap(),
            "# Conventions\nUse rustfmt.\n"
        );
    }

    #[test]
    fn charter_approved_is_untouched_when_present() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "starter", "Starter", false).unwrap();

        let approved_path = target.path().join(".pitcrew/charter.approved");
        write_file(&approved_path, "sha256:abc123\n");
        write_file(
            &target.path().join("pitcrew.toml"),
            "config_version = 1\nhub = \"codex\"\n",
        );

        apply(target.path(), home.path(), "starter", true).unwrap();
        assert_eq!(
            fs::read_to_string(&approved_path).unwrap(),
            "sha256:abc123\n"
        );
    }

    #[test]
    fn invalid_preset_toml_and_bad_names_are_refused() {
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();

        for bad in ["..", "a/b", "../escape", "a\\b", "", "-bad"] {
            assert!(
                plan_apply(target.path(), home.path(), bad, false).is_err(),
                "{bad:?}"
            );
            assert!(
                apply(target.path(), home.path(), bad, false).is_err(),
                "{bad:?}"
            );
        }

        // Valid manifest, invalid TOML (parse error).
        let bad_dir = home.path().join("bad-toml");
        write_file(
            &bad_dir.join("preset.json"),
            r#"{"version":1,"name":"bad-toml","description":"broken"}"#,
        );
        write_file(&bad_dir.join("pitcrew.toml"), "[broken");

        let err = plan_apply(target.path(), home.path(), "bad-toml", false).unwrap_err();
        assert!(err.contains("invalid pitcrew.toml"), "{err}");
        let err = apply(target.path(), home.path(), "bad-toml", false).unwrap_err();
        assert!(err.contains("invalid pitcrew.toml"), "{err}");
        assert!(!target.path().join("pitcrew.toml").exists());

        // Valid TOML syntax, invalid pitcrew config version.
        let wrong_ver = home.path().join("wrong-cfg");
        write_file(
            &wrong_ver.join("preset.json"),
            r#"{"version":1,"name":"wrong-cfg","description":"bad version"}"#,
        );
        write_file(&wrong_ver.join("pitcrew.toml"), "config_version = 99\n");
        assert!(apply(target.path(), home.path(), "wrong-cfg", false).is_err());
        assert!(!target.path().join("pitcrew.toml").exists());
    }

    #[test]
    fn preset_entry_with_dotdot_is_rejected() {
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let preset_dir = home.path().join("evil");
        write_file(
            &preset_dir.join("preset.json"),
            r#"{"version":1,"name":"evil","description":"bad path"}"#,
        );
        write_file(
            &preset_dir.join("pitcrew.toml"),
            "config_version = 1\nhub = \"claude\"\n",
        );
        write_file(&preset_dir.join("skills/safe..bad/SKILL.md"), "nope");

        let err = plan_apply(target.path(), home.path(), "evil", false).unwrap_err();
        assert!(err.contains(".."), "{err}");
        assert!(apply(target.path(), home.path(), "evil", false).is_err());
        assert!(!target.path().join("pitcrew.toml").exists());
    }

    #[test]
    fn rollback_restores_bak_when_later_write_fails() {
        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "starter", "Starter", false).unwrap();

        let old_toml = "config_version = 1\nhub = \"codex\"\n";
        write_file(&target.path().join("pitcrew.toml"), old_toml);
        // Make conventions.md a directory so replacing it with a file fails.
        fs::create_dir_all(target.path().join(".pitcrew/brain/conventions.md")).unwrap();

        let err = apply(target.path(), home.path(), "starter", true).unwrap_err();
        assert!(err.contains("conventions.md"), "{err}");
        assert_eq!(
            fs::read_to_string(target.path().join("pitcrew.toml")).unwrap(),
            old_toml
        );
        assert!(!target.path().join("pitcrew.toml.bak").exists());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_in_preset_are_skipped_when_applying() {
        use std::os::unix::fs::symlink;

        let source = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        setup_apply_project(source.path());
        save(source.path(), home.path(), "linked", "Links", false).unwrap();

        let secret = outside.path().join("secret.txt");
        write_file(&secret, "top secret");

        let preset_dir = home.path().join("linked");
        symlink(&secret, preset_dir.join("skills/rust-check/linked.txt")).unwrap();
        fs::remove_file(preset_dir.join("brain/conventions.md")).unwrap();
        symlink(&secret, preset_dir.join("brain/conventions.md")).unwrap();

        apply(target.path(), home.path(), "linked", false).unwrap();
        assert!(
            !target
                .path()
                .join(".pitcrew/brain/skills/rust-check/linked.txt")
                .exists()
        );
        assert!(!target.path().join(".pitcrew/brain/conventions.md").exists());
    }
}
