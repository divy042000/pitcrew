//! What worked for each kind of card: who did it, and where.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Recipes needed before a hint is given.
pub const MIN_FOR_HINT: usize = 5;
/// Folders named in a hint.
const FOLDERS: usize = 3;

/// One merged card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipe {
    /// The CLI that did it.
    pub cli: String,
    /// The model, if one was chosen.
    pub model: Option<String>,
    /// The org-chart role it was done as.
    pub role: Option<String>,
    /// The card's difficulty.
    pub difficulty: String,
    /// Input and output tokens, if reported.
    pub tokens: Option<u64>,
    /// The files the card was limited to.
    pub files_in_scope: Vec<String>,
}

fn file(brain: &Path, kind: &str) -> io::Result<std::path::PathBuf> {
    let plain = !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    if !plain {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{kind}` can't be used as a recipe name"),
        ));
    }
    Ok(brain.join("recipes").join(format!("{kind}.jsonl")))
}

/// Adds a recipe for cards of `kind`.
pub fn record(brain: &Path, kind: &str, recipe: &Recipe) -> io::Result<()> {
    let path = file(brain, kind)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut line = serde_json::to_string(recipe).map_err(io::Error::other)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// The recipes kept for `kind`, oldest first. Lines that can't be read are skipped.
#[must_use]
pub fn read(brain: &Path, kind: &str) -> Vec<Recipe> {
    let Some(text) = file(brain, kind)
        .ok()
        .and_then(|p| fs::read_to_string(p).ok())
    else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The most common value, ties broken by the smaller one so the answer is stable.
fn most_common<'a>(items: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for item in items {
        *counts.entry(item).or_insert(0) += 1;
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    ranked
}

/// One line of advice from earlier merges of the same kind, once there are at
/// least [`MIN_FOR_HINT`] of them: who usually did them and in which folders.
#[must_use]
pub fn hint(recipes: &[Recipe]) -> Option<String> {
    if recipes.len() < MIN_FOR_HINT {
        return None;
    }
    let staff: Vec<String> = recipes
        .iter()
        .map(|r| match &r.model {
            Some(model) => format!("{}:{model}", r.cli),
            None => r.cli.clone(),
        })
        .collect();
    let (who, _) = *most_common(staff.iter().map(String::as_str)).first()?;
    let folders: Vec<String> = recipes
        .iter()
        .flat_map(|r| r.files_in_scope.iter())
        .map(|f| f.rsplit_once('/').map_or(".", |(dir, _)| dir).to_string())
        .collect();
    let top: Vec<&str> = most_common(folders.iter().map(String::as_str))
        .into_iter()
        .take(FOLDERS)
        .map(|(folder, _)| folder)
        .collect();
    let places = if top.is_empty() {
        String::new()
    } else {
        format!(" touching {}", top.join(", "))
    };
    Some(format!(
        "Similar cards were done by {who}{places} ({} so far).",
        recipes.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(cli: &str, files: &[&str]) -> Recipe {
        Recipe {
            cli: cli.into(),
            model: Some("m".into()),
            role: None,
            difficulty: "routine".into(),
            tokens: Some(100),
            files_in_scope: files.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn recipes_are_kept_per_kind_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        record(dir.path(), "tests", &recipe("codex", &["src/a.rs"])).unwrap();
        record(dir.path(), "tests", &recipe("agy", &[])).unwrap();
        record(dir.path(), "docs", &recipe("agy", &[])).unwrap();
        assert_eq!(read(dir.path(), "tests").len(), 2);
        assert_eq!(read(dir.path(), "docs").len(), 1);
        assert_eq!(read(dir.path(), "chore").len(), 0);
        assert!(record(dir.path(), "../x", &recipe("a", &[])).is_err());
    }

    #[test]
    fn a_hint_needs_enough_recipes_and_names_the_usual_staff_and_folders() {
        let mut recipes = vec![
            recipe("codex", &["src/api/a.rs"]),
            recipe("codex", &["src/api/b.rs"]),
            recipe("agy", &["web/x.js"]),
            recipe("codex", &["src/api/c.rs", "tests/t.rs"]),
        ];
        assert_eq!(hint(&recipes), None);
        recipes.push(recipe("codex", &["README.md"]));
        let text = hint(&recipes).unwrap();
        assert_eq!(
            text,
            "Similar cards were done by codex:m touching src/api, ., tests (5 so far)."
        );
    }
}
