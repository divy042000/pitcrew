//! Full-text search over the brain and the repository outline, ranked with BM25.
//!
//! A small index built in memory: the brain is a few hundred files at most, so
//! nothing here needs a search engine.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;

use serde::Serialize;

use crate::map::FileOutline;

/// BM25 term saturation.
const K1: f64 = 1.2;
/// BM25 length normalisation.
const B: f64 = 0.75;
/// Longest brain file indexed.
const MAX_FILE: u64 = 200 * 1024;
/// Characters of a document shown in a hit.
const SNIPPET: usize = 300;
/// Brain folders that hold bookkeeping rather than knowledge.
const SKIPPED: [&str; 1] = ["jobs"];

/// One search result.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hit {
    /// Where it is: `brain/<path>` for a brain file, else a repository path.
    pub path: String,
    /// BM25 score; higher is better.
    pub score: f64,
    /// The start of the document.
    pub snippet: String,
}

struct Doc {
    path: String,
    snippet: String,
    terms: HashMap<String, u32>,
    length: usize,
}

/// An in-memory index.
pub struct Index {
    docs: Vec<Doc>,
    /// In how many documents each term appears.
    frequency: HashMap<String, usize>,
    average_length: f64,
}

/// Splits `text` into lowercase search terms. `snake_case` and `camelCase`
/// words also give their parts, so `listOrders` and `list_orders` meet.
#[must_use]
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut previous: Option<char> = None;
        for c in word.chars() {
            let boundary = previous.is_some_and(|p| {
                (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic())
            });
            if boundary && !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            current.push(c);
            previous = Some(c);
        }
        parts.push(current);
        out.push(word.to_lowercase());
        if parts.len() > 1 {
            out.extend(parts.into_iter().map(|p| p.to_lowercase()));
        }
    }
    out.retain(|t| t.chars().count() > 1);
    out
}

fn clip(text: &str) -> String {
    text.trim().chars().take(SNIPPET).collect()
}

/// Brain files worth searching, as (path under `brain/`, text).
fn brain_documents(brain: &Path) -> io::Result<Vec<(String, String)>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, String)>) -> io::Result<()> {
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if !SKIPPED.contains(&name.as_str()) {
                    walk(&path, &format!("{prefix}{name}/"), out)?;
                }
            } else if kind.is_file()
                && matches!(
                    Path::new(&name).extension().and_then(|e| e.to_str()),
                    Some("md" | "json")
                )
                && entry.metadata()?.len() <= MAX_FILE
                && let Ok(text) = fs::read_to_string(&path)
            {
                out.push((format!("brain/{prefix}{name}"), text));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    match walk(brain, "", &mut out) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        other => other?,
    }
    Ok(out)
}

impl Index {
    /// Indexes the brain's `.md` and `.json` files and the repository outline
    /// (each file's path and symbols). A missing brain folder is an empty brain.
    pub fn build(brain: &Path, repo: &[FileOutline]) -> io::Result<Self> {
        let mut documents = brain_documents(brain)?;
        documents.extend(repo.iter().map(|file| {
            (
                file.path.clone(),
                format!("{} {}", file.path, file.symbols.join(" ")),
            )
        }));
        Ok(Self::from_documents(documents))
    }

    /// An index over (path, text) pairs.
    #[must_use]
    pub fn from_documents(documents: Vec<(String, String)>) -> Self {
        let mut docs = Vec::new();
        let mut frequency: HashMap<String, usize> = HashMap::new();
        for (path, text) in documents {
            let mut terms: HashMap<String, u32> = HashMap::new();
            let all = tokens(&text);
            let length = all.len();
            for term in all {
                *terms.entry(term).or_default() += 1;
            }
            for term in terms.keys() {
                *frequency.entry(term.clone()).or_default() += 1;
            }
            docs.push(Doc {
                snippet: clip(&text),
                path,
                terms,
                length,
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let average_length = if docs.is_empty() {
            0.0
        } else {
            docs.iter().map(|d| d.length).sum::<usize>() as f64 / docs.len() as f64
        };
        Self {
            docs,
            frequency,
            average_length,
        }
    }

    /// The best matches first, at most `limit`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
        let wanted: HashSet<String> = tokens(query).into_iter().collect();
        if wanted.is_empty() || self.docs.is_empty() {
            return Vec::new();
        }
        let count = self.docs.len() as f64;
        let mut hits: Vec<Hit> = self
            .docs
            .iter()
            .filter_map(|doc| {
                let score: f64 = wanted
                    .iter()
                    .filter_map(|term| {
                        let tf = f64::from(*doc.terms.get(term)?);
                        let containing = *self.frequency.get(term)? as f64;
                        let idf = (1.0 + (count - containing + 0.5) / (containing + 0.5)).ln();
                        let norm = 1.0 - B + B * doc.length as f64 / self.average_length.max(1.0);
                        Some(idf * tf * (K1 + 1.0) / (tf + K1 * norm))
                    })
                    .sum();
                (score > 0.0).then(|| Hit {
                    path: doc.path.clone(),
                    score,
                    snippet: doc.snippet.clone(),
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
        });
        hits.truncate(limit);
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(docs: &[(&str, &str)]) -> Index {
        Index::from_documents(
            docs.iter()
                .map(|(p, t)| ((*p).to_string(), (*t).to_string()))
                .collect(),
        )
    }

    #[test]
    fn terms_split_snake_and_camel_case() {
        assert_eq!(tokens("list_orders"), ["list", "orders"]);
        let camel = tokens("listOrders");
        assert!(camel.contains(&"listorders".to_string()));
        assert!(camel.contains(&"list".to_string()));
        assert!(camel.contains(&"orders".to_string()));
        // One-letter terms are noise.
        assert_eq!(tokens("a b cd"), ["cd"]);
    }

    #[test]
    fn more_occurrences_rank_higher() {
        let found = index(&[
            (
                "once.md",
                "the cursor is mentioned here and other words follow",
            ),
            ("twice.md", "cursor cursor and more about the pagination"),
            ("none.md", "nothing relevant at all"),
        ])
        .search("cursor", 10);
        let order: Vec<&str> = found.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(order, ["twice.md", "once.md"]);
    }

    #[test]
    fn camel_case_queries_find_snake_case_names() {
        let found = index(&[
            ("src/orders.rs", "src/orders.rs list_orders create_order"),
            ("src/users.rs", "src/users.rs list_users"),
        ])
        .search("listOrders", 5);
        assert_eq!(found[0].path, "src/orders.rs");
    }

    #[test]
    fn empty_or_unknown_queries_find_nothing_and_limit_applies() {
        let idx = index(&[("a.md", "alpha beta"), ("b.md", "alpha gamma")]);
        assert_eq!(idx.search("", 5).len(), 0);
        assert_eq!(idx.search("   ", 5).len(), 0);
        assert_eq!(idx.search("zebra", 5).len(), 0);
        assert_eq!(idx.search("alpha", 1).len(), 1);
        assert_eq!(index(&[]).search("alpha", 5).len(), 0);
    }

    #[test]
    fn the_brain_and_the_outline_are_both_searched() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("summaries")).unwrap();
        fs::create_dir_all(dir.path().join("jobs/J")).unwrap();
        fs::write(
            dir.path().join("prd.md"),
            "# Orders API\nPagination with a cursor.",
        )
        .unwrap();
        fs::write(
            dir.path().join("summaries/C-1.md"),
            "Added the cursor type.",
        )
        .unwrap();
        fs::write(dir.path().join("jobs/J/map.json"), "{\"cursor\": 1}").unwrap();
        fs::write(dir.path().join("image.png"), "cursor").unwrap();
        let repo = [FileOutline {
            path: "src/cursor.rs".into(),
            symbols: vec!["Cursor".into(), "next_page".into()],
        }];
        let idx = Index::build(dir.path(), &repo).unwrap();
        let paths: Vec<String> = idx
            .search("cursor", 10)
            .into_iter()
            .map(|h| h.path)
            .collect();
        assert!(paths.contains(&"brain/prd.md".to_string()), "{paths:?}");
        assert!(
            paths.contains(&"brain/summaries/C-1.md".to_string()),
            "{paths:?}"
        );
        assert!(paths.contains(&"src/cursor.rs".to_string()), "{paths:?}");
        assert!(
            !paths
                .iter()
                .any(|p| p.contains("jobs") || p.contains("image")),
            "{paths:?}"
        );
        // A brain that doesn't exist yet is just empty.
        assert_eq!(
            Index::build(&dir.path().join("missing"), &[])
                .unwrap()
                .search("x1", 3)
                .len(),
            0
        );
    }
}
