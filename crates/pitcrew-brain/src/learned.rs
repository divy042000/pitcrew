//! Files that cards turned out to need, remembered for later cards that touch
//! the same folders. Old lessons fade.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Where the lessons are kept, inside the brain.
const FILE: &str = "learned.json";
/// What an old lesson keeps of its weight each time its folder is used again.
const DECAY: f64 = 0.8;
/// Lessons lighter than this are forgotten.
const FAINT: f64 = 0.2;
/// Most files suggested to a card.
const SUGGESTED: usize = 5;

/// Folder, then file, then weight.
type Lessons = BTreeMap<String, BTreeMap<String, f64>>;

fn folder(file: &str) -> String {
    file.rsplit_once('/')
        .map_or_else(String::new, |(dir, _)| dir.to_string())
}

fn load(brain: &Path) -> Lessons {
    fs::read_to_string(brain.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Remembers that work on `scope` also needed `needed`.
pub fn record(brain: &Path, scope: &[String], needed: &[String]) -> std::io::Result<()> {
    let folders: BTreeSet<String> = scope.iter().map(|f| folder(f)).collect();
    if folders.is_empty() {
        return Ok(());
    }
    let mut lessons = load(brain);
    for dir in folders {
        let files = lessons.entry(dir).or_default();
        for weight in files.values_mut() {
            *weight *= DECAY;
        }
        for file in needed.iter().filter(|f| !scope.contains(f)) {
            *files.entry(file.clone()).or_default() += 1.0;
        }
        files.retain(|_, w| *w >= FAINT);
    }
    lessons.retain(|_, files| !files.is_empty());
    fs::create_dir_all(brain)?;
    fs::write(brain.join(FILE), serde_json::to_vec_pretty(&lessons)?)
}

/// The files most often needed by work on `scope`, strongest first.
#[must_use]
pub fn suggest(brain: &Path, scope: &[String]) -> Vec<String> {
    let folders: BTreeSet<String> = scope.iter().map(|f| folder(f)).collect();
    let lessons = load(brain);
    let mut weights: BTreeMap<&String, f64> = BTreeMap::new();
    for files in folders.iter().filter_map(|d| lessons.get(d)) {
        for (file, weight) in files.iter().filter(|(f, _)| !scope.contains(f)) {
            *weights.entry(file).or_default() += weight;
        }
    }
    let mut ranked: Vec<(&String, f64)> = weights.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ranked
        .into_iter()
        .take(SUGGESTED)
        .map(|(file, _)| file.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_needed_file_is_suggested_to_the_same_folder_and_fades() {
        let dir = tempfile::tempdir().unwrap();
        let scope = vec!["src/a.rs".to_string()];
        let needed = vec!["src/types.rs".to_string(), "src/a.rs".to_string()];
        record(dir.path(), &scope, &needed).unwrap();
        let other = vec!["src/b.rs".to_string()];
        assert_eq!(suggest(dir.path(), &other), ["src/types.rs"]);
        assert_eq!(suggest(dir.path(), &["docs/x.md".to_string()]).len(), 0);
        for _ in 0..10 {
            record(dir.path(), &scope, &[]).unwrap();
        }
        assert_eq!(suggest(dir.path(), &other).len(), 0);
    }
}
