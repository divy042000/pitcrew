//! Named, reusable presets of project setup copied out of a project without
//! machine-specific runner details, history, or credentials.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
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
        assert_eq!(info.org_roles, vec!["lead", "svp"]);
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
        assert!(err.contains("parsed"), "{err}");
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
}
