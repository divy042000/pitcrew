//! How risky a change is, judged from what it touched. An agent's own rating
//! can raise this but never lower it.

use crate::card::Risk;

/// Changes to more files than this are at least medium risk.
const MANY_FILES: usize = 10;

/// File names that pin or declare dependencies.
const DEPENDENCIES: [&str; 14] = [
    "cargo.toml",
    "cargo.lock",
    "package.json",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "pyproject.toml",
    "poetry.lock",
    "requirements.txt",
    "setup.py",
    "go.mod",
    "go.sum",
    "gemfile",
    "gemfile.lock",
];

/// File names that change how the project is built, checked or run.
const BUILD: [&str; 6] = [
    "build.rs",
    "dockerfile",
    "docker-compose.yml",
    "makefile",
    "pitcrew.toml",
    ".gitattributes",
];

/// Folders whose contents decide what runs, or what happens to data.
const FOLDERS: [&str; 4] = [".github", ".circleci", "migrations", ".cargo"];

/// Words in a path that suggest security or money.
const SENSITIVE: [&str; 5] = ["auth", "payment", "billing", "secret", "crypto"];

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path from the repository root, with `/` separators.
    pub path: String,
    /// Whether the change removes it.
    pub deleted: bool,
}

/// Whether `path` is `entry` or inside the folder `entry`, ignoring case.
#[must_use]
pub fn is_within(path: &str, entry: &str) -> bool {
    let entry = entry.trim_end_matches('/').to_ascii_lowercase();
    path.to_ascii_lowercase()
        .strip_prefix(&entry)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Why one file makes a change high risk, if it does.
fn alarm(change: &Change, protected: &[String]) -> Option<String> {
    let path = change.path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    let guarded = protected.iter().any(|p| is_within(&path, p));
    let reason = if guarded {
        "is protected"
    } else if change.deleted {
        "is deleted"
    } else if DEPENDENCIES.contains(&name) {
        "declares dependencies"
    } else if BUILD.contains(&name) {
        "changes how things are built or checked"
    } else if path.split('/').any(|part| FOLDERS.contains(&part)) {
        "is in a CI, migration or build settings folder"
    } else if SENSITIVE.iter().any(|word| path.contains(word)) {
        "looks security or money related"
    } else {
        return None;
    };
    Some(format!("{} {reason}", change.path))
}

/// The risk of a set of changes, and the reasons for anything above low.
/// `protected` lists files and folders that always need the founder.
#[must_use]
pub fn classify(changes: &[Change], protected: &[String]) -> (Risk, Vec<String>) {
    let alarms: Vec<String> = changes.iter().filter_map(|c| alarm(c, protected)).collect();
    if !alarms.is_empty() {
        return (Risk::High, alarms);
    }
    // The first two folders of a path stand for its module.
    let mut modules: Vec<Vec<&str>> = changes
        .iter()
        .map(|c| {
            let mut folders: Vec<&str> = c.path.split('/').collect();
            folders.pop();
            folders.truncate(2);
            folders
        })
        .collect();
    modules.sort();
    modules.dedup();
    let mut reasons = Vec::new();
    if modules.len() > 1 {
        reasons.push(format!("touches {} modules", modules.len()));
    }
    if changes.len() > MANY_FILES {
        reasons.push(format!("changes {} files", changes.len()));
    }
    let risk = if reasons.is_empty() {
        Risk::Low
    } else {
        Risk::Medium
    };
    (risk, reasons)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn risk(paths: &[&str]) -> Risk {
        let changes: Vec<Change> = paths
            .iter()
            .map(|p| Change {
                path: (*p).to_string(),
                deleted: false,
            })
            .collect();
        classify(&changes, &["docs/legal".to_string()]).0
    }

    #[test]
    fn each_trigger_makes_a_change_high_risk() {
        for path in [
            "Cargo.toml",
            "web/package-lock.json",
            "build.rs",
            "pitcrew.toml",
            ".github/workflows/ci.yml",
            "db/migrations/001.sql",
            "src/auth/login.rs",
            "src/PaymentService.ts",
            "docs/legal/terms.md",
        ] {
            assert_eq!(risk(&[path]), Risk::High, "{path}");
        }
        let deleted = Change {
            path: "src/a.rs".into(),
            deleted: true,
        };
        assert_eq!(classify(&[deleted], &[]).0, Risk::High);
    }

    #[test]
    fn spread_and_size_make_a_change_medium_risk() {
        assert_eq!(risk(&["src/a.rs", "src/b.rs"]), Risk::Low);
        assert_eq!(risk(&["docs/legally.md"]), Risk::Low);
        assert_eq!(risk(&["src/a.rs", "tests/a.rs"]), Risk::Medium);
        let many: Vec<String> = (0..11).map(|n| format!("src/{n}.rs")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(risk(&many), Risk::Medium);
    }
}
