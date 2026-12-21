//! Per-developer dashboard settings stored in `.pitcrew/dashboard.json`.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

const SETTINGS_DIR: &str = ".pitcrew";
const SETTINGS_FILE: &str = "dashboard.json";

const ALLOWED_START_VIEWS: &[&str] = &["now", "work", "insights", "setup"];
const ALLOWED_THEMES: &[&str] = &["system", "light", "dark"];
const ALLOWED_DENSITIES: &[&str] = &["comfortable", "compact"];
const ALLOWED_PANELS: &[&str] = &["needs_you", "terminals", "activity"];
const REFRESH_SECONDS_RANGE: std::ops::RangeInclusive<u32> = 2..=60;
const HISTORY_LIMIT_RANGE: std::ops::RangeInclusive<u32> = 10..=500;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Per-developer preferences for the pitcrew dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DashboardSettings {
    /// Initial view shown when opening the dashboard (`now`, `work`, `insights`, or `setup`).
    pub start_view: String,
    /// Visual theme (`system`, `light`, or `dark`).
    pub theme: String,
    /// Layout density (`comfortable` or `compact`).
    pub density: String,
    /// Auto-refresh interval in seconds (`2..=60`).
    pub refresh_seconds: u32,
    /// Maximum number of history entries to display (`10..=500`).
    pub history_limit: u32,
    /// Ordered list of visible panels drawn from `needs_you`, `terminals`, and `activity` (no duplicates; may be empty).
    pub panels: Vec<String>,
    /// Whether to notify when work is waiting on the developer.
    pub notify_waiting: bool,
    /// Whether to notify when work fails.
    pub notify_failed: bool,
    /// Whether to notify when work is paused.
    pub notify_paused: bool,
}

impl Default for DashboardSettings {
    fn default() -> Self {
        Self {
            start_view: "now".to_string(),
            theme: "system".to_string(),
            density: "comfortable".to_string(),
            refresh_seconds: 3,
            history_limit: 50,
            panels: ALLOWED_PANELS.iter().map(|p| (*p).to_string()).collect(),
            notify_waiting: true,
            notify_failed: true,
            notify_paused: false,
        }
    }
}

impl DashboardSettings {
    /// Checks that every field holds a supported value, returning a plain-English error naming the bad field and allowed values.
    pub fn validate(&self) -> Result<(), String> {
        if !ALLOWED_START_VIEWS.contains(&self.start_view.as_str()) {
            return Err(format!(
                "start_view must be one of {} (got {:?})",
                ALLOWED_START_VIEWS.join(", "),
                self.start_view
            ));
        }
        if !ALLOWED_THEMES.contains(&self.theme.as_str()) {
            return Err(format!(
                "theme must be one of {} (got {:?})",
                ALLOWED_THEMES.join(", "),
                self.theme
            ));
        }
        if !ALLOWED_DENSITIES.contains(&self.density.as_str()) {
            return Err(format!(
                "density must be one of {} (got {:?})",
                ALLOWED_DENSITIES.join(", "),
                self.density
            ));
        }
        if !REFRESH_SECONDS_RANGE.contains(&self.refresh_seconds) {
            return Err(format!(
                "refresh_seconds must be between {} and {} (got {})",
                REFRESH_SECONDS_RANGE.start(),
                REFRESH_SECONDS_RANGE.end(),
                self.refresh_seconds
            ));
        }
        if !HISTORY_LIMIT_RANGE.contains(&self.history_limit) {
            return Err(format!(
                "history_limit must be between {} and {} (got {})",
                HISTORY_LIMIT_RANGE.start(),
                HISTORY_LIMIT_RANGE.end(),
                self.history_limit
            ));
        }
        let mut seen = HashSet::new();
        for panel in &self.panels {
            if !ALLOWED_PANELS.contains(&panel.as_str()) {
                return Err(format!(
                    "panels entries must be drawn from {} (got {panel:?})",
                    ALLOWED_PANELS.join(", ")
                ));
            }
            if !seen.insert(panel.as_str()) {
                return Err(format!(
                    "panels must not contain duplicates (repeated {panel:?}); allowed values are {}",
                    ALLOWED_PANELS.join(", ")
                ));
            }
        }
        Ok(())
    }
}

/// Returns the path to the dashboard settings file under `root` (`root/.pitcrew/dashboard.json`).
#[must_use]
pub fn path(root: &Path) -> PathBuf {
    root.join(SETTINGS_DIR).join(SETTINGS_FILE)
}

/// Loads dashboard settings from `root/.pitcrew/dashboard.json`.
///
/// A missing file returns the defaults with no warning. Any unreadable file,
/// invalid JSON, unknown field, or invalid value falls back to the defaults
/// along with a warning explaining that the file was ignored and why.
#[must_use]
pub fn load(root: &Path) -> (DashboardSettings, Option<String>) {
    let target = path(root);
    let text = match fs::read_to_string(&target) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return (DashboardSettings::default(), None);
        }
        Err(err) => {
            return (
                DashboardSettings::default(),
                Some(format!(
                    "Ignored {}: could not read file ({err}). Using defaults.",
                    target.display()
                )),
            );
        }
    };

    let settings: DashboardSettings = match serde_json::from_str(&text) {
        Ok(settings) => settings,
        Err(err) => {
            return (
                DashboardSettings::default(),
                Some(format!(
                    "Ignored {}: invalid JSON or unknown field ({err}). Using defaults.",
                    target.display()
                )),
            );
        }
    };

    if let Err(err) = settings.validate() {
        return (
            DashboardSettings::default(),
            Some(format!(
                "Ignored {}: {err}. Using defaults.",
                target.display()
            )),
        );
    }

    (settings, None)
}

/// Validates and atomically saves `settings` as pretty JSON to `root/.pitcrew/dashboard.json`.
///
/// Refuses invalid settings without creating or modifying any files. Creates
/// the `.pitcrew` directory if missing, writes to a temporary file in the same
/// directory, and renames it over the target file.
pub fn save(root: &Path, settings: &DashboardSettings) -> Result<(), String> {
    settings.validate()?;

    let mut json = serde_json::to_string_pretty(settings)
        .map_err(|err| format!("Could not serialize dashboard settings: {err}"))?;
    json.push('\n');

    let target = path(root);
    let dir = target.parent().ok_or_else(|| {
        format!(
            "Dashboard settings path has no parent: {}",
            target.display()
        )
    })?;
    fs::create_dir_all(dir).map_err(|err| format!("Could not create {}: {err}", dir.display()))?;

    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{SETTINGS_FILE}.{}.{seq}.tmp", std::process::id()));

    let write_result = (|| -> io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Could not write {}: {err}", tmp.display()));
    }

    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Could not replace {}: {err}", target.display()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate() {
        let settings = DashboardSettings::default();
        assert_eq!(settings.start_view, "now");
        assert_eq!(settings.theme, "system");
        assert_eq!(settings.density, "comfortable");
        assert_eq!(settings.refresh_seconds, 3);
        assert_eq!(settings.history_limit, 50);
        assert_eq!(settings.panels, vec!["needs_you", "terminals", "activity"]);
        assert!(settings.notify_waiting);
        assert!(settings.notify_failed);
        assert!(!settings.notify_paused);
        assert_eq!(settings.validate(), Ok(()));
    }

    #[test]
    fn path_points_to_pitcrew_dashboard_json() {
        let root = Path::new("project");
        assert_eq!(path(root), root.join(".pitcrew").join("dashboard.json"));
    }

    #[test]
    fn missing_file_loads_defaults_without_warning() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, warning) = load(dir.path());
        assert_eq!(settings, DashboardSettings::default());
        assert!(warning.is_none());
    }

    #[test]
    fn each_fields_bad_value_is_refused_naming_the_field() {
        let cases: Vec<(&str, DashboardSettings)> = vec![
            (
                "start_view",
                DashboardSettings {
                    start_view: "bogus".into(),
                    ..DashboardSettings::default()
                },
            ),
            (
                "theme",
                DashboardSettings {
                    theme: "neon".into(),
                    ..DashboardSettings::default()
                },
            ),
            (
                "density",
                DashboardSettings {
                    density: "spacious".into(),
                    ..DashboardSettings::default()
                },
            ),
            (
                "refresh_seconds",
                DashboardSettings {
                    refresh_seconds: 1,
                    ..DashboardSettings::default()
                },
            ),
            (
                "refresh_seconds",
                DashboardSettings {
                    refresh_seconds: 61,
                    ..DashboardSettings::default()
                },
            ),
            (
                "history_limit",
                DashboardSettings {
                    history_limit: 9,
                    ..DashboardSettings::default()
                },
            ),
            (
                "history_limit",
                DashboardSettings {
                    history_limit: 501,
                    ..DashboardSettings::default()
                },
            ),
            (
                "panels",
                DashboardSettings {
                    panels: vec!["unknown".into()],
                    ..DashboardSettings::default()
                },
            ),
            (
                "panels",
                DashboardSettings {
                    panels: vec!["activity".into(), "activity".into()],
                    ..DashboardSettings::default()
                },
            ),
        ];

        for (field, settings) in cases {
            let err = settings.validate().unwrap_err();
            assert!(
                err.contains(field),
                "expected error for {field:?} to name the field, got: {err}"
            );
        }
    }

    #[test]
    fn boundary_values_and_empty_panels_validate() {
        let low = DashboardSettings {
            start_view: "setup".into(),
            theme: "dark".into(),
            density: "compact".into(),
            refresh_seconds: 2,
            history_limit: 10,
            panels: Vec::new(),
            notify_waiting: false,
            notify_failed: false,
            notify_paused: true,
        };
        assert_eq!(low.validate(), Ok(()));

        let high = DashboardSettings {
            start_view: "insights".into(),
            theme: "light".into(),
            refresh_seconds: 60,
            history_limit: 500,
            ..low
        };
        assert_eq!(high.validate(), Ok(()));
    }

    #[test]
    fn unknown_field_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let target = path(dir.path());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, r#"{"theme":"dark","mystery":true}"#).unwrap();

        let (settings, warning) = load(dir.path());
        assert_eq!(settings, DashboardSettings::default());
        let msg = warning.expect("expected warning for unknown field");
        assert!(msg.contains("Ignored"), "{msg}");
        assert!(msg.contains("mystery"), "{msg}");
    }

    #[test]
    fn broken_file_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let target = path(dir.path());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, "{ not valid json").unwrap();

        let (settings, warning) = load(dir.path());
        assert_eq!(settings, DashboardSettings::default());
        let msg = warning.expect("expected warning for broken file");
        assert!(msg.contains("Ignored"), "{msg}");
    }

    #[test]
    fn invalid_value_in_file_falls_back_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let target = path(dir.path());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, r#"{"refresh_seconds":999}"#).unwrap();

        let (settings, warning) = load(dir.path());
        assert_eq!(settings, DashboardSettings::default());
        let msg = warning.expect("expected warning for invalid value");
        assert!(msg.contains("Ignored"), "{msg}");
        assert!(msg.contains("refresh_seconds"), "{msg}");
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let expected = DashboardSettings {
            start_view: "work".into(),
            theme: "dark".into(),
            density: "compact".into(),
            refresh_seconds: 15,
            history_limit: 120,
            panels: vec!["activity".into(), "needs_you".into()],
            notify_waiting: false,
            notify_failed: true,
            notify_paused: true,
        };

        save(dir.path(), &expected).unwrap();
        let (loaded, warning) = load(dir.path());
        assert!(warning.is_none());
        assert_eq!(loaded, expected);
    }

    #[test]
    fn refused_save_leaves_existing_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let original = DashboardSettings {
            theme: "light".into(),
            ..DashboardSettings::default()
        };
        save(dir.path(), &original).unwrap();
        let target = path(dir.path());
        let before = fs::read_to_string(&target).unwrap();

        let invalid = DashboardSettings {
            density: "tiny".into(),
            ..original
        };
        let err = save(dir.path(), &invalid).unwrap_err();
        assert!(err.contains("density"), "{err}");

        let after = fs::read_to_string(&target).unwrap();
        assert_eq!(after, before);
    }
}
