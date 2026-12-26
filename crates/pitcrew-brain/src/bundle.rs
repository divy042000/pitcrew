//! The context given to a worker with a card: only what the card needs, in a
//! fixed order so that a CLI's prompt cache can reuse the start of it.

use std::fmt::Write as _;
use std::path::Path;

use pitcrew_core::TaskCard;

use crate::read;
use crate::search::Index;

/// Search hits added at the end.
const HITS: usize = 8;

/// A card's context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// The context, ready to put in a prompt.
    pub text: String,
    /// What didn't fit in the budget, by path or name, most useful first.
    pub dropped: Vec<String>,
}

/// A rough count of tokens: four characters each.
fn tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Builds the context for `card` within `budget_tokens`, in this order: the
/// project conventions, the card's own references, its interfaces, summaries of
/// the cards it depends on, and the best search hits for its title and goal.
/// Items are added until the next would pass the budget; it and everything
/// after it are listed in `dropped`.
#[must_use]
pub fn build(brain: &Path, index: &Index, card: &TaskCard, budget_tokens: usize) -> Bundle {
    // (label, text)
    let mut items: Vec<(String, String)> = Vec::new();
    let references =
        std::iter::once("conventions.md").chain(card.context_refs.iter().map(String::as_str));
    for reference in references {
        if let Some(text) = read(brain, reference) {
            items.push((reference.to_string(), text));
        }
    }
    if !card.contracts.is_empty() {
        let text = card.contracts.iter().fold(String::new(), |mut out, c| {
            let _ = writeln!(out, "- {} {}: {}", c.kind, c.name, c.shape);
            out
        });
        items.push(("interfaces".to_string(), text));
    }
    for dependency in &card.depends_on {
        let path = format!("summaries/{dependency}.md");
        if let Some(text) = read(brain, &path) {
            items.push((path, text));
        }
    }
    let learned = crate::learned::suggest(brain, &card.files_in_scope);
    if !learned.is_empty() {
        items.push((
            "files earlier cards here needed".to_string(),
            learned.join("\n"),
        ));
    }
    let recipes = crate::recipes::read(brain, card.kind.as_str());
    if let Some(text) = crate::recipes::hint(&recipes) {
        items.push(("hint".to_string(), text));
    }
    let file_of = |label: &str| label.split('#').next().unwrap_or(label).to_string();
    let asked = format!("{} {}", card.title, card.goal);
    let mut hits = 0;
    for hit in index.search(&asked, HITS + items.len()) {
        // Already included under its own name.
        let named = hit.path.strip_prefix("brain/").unwrap_or(&hit.path);
        if hits < HITS && items.iter().all(|(label, _)| file_of(label) != named) {
            items.push((hit.path, hit.snippet));
            hits += 1;
        }
    }

    let mut bundle = Bundle {
        text: String::new(),
        dropped: Vec::new(),
    };
    let mut used = 0;
    let mut full = false;
    for (label, text) in items {
        let section = format!("\n--- {label} ---\n{}\n", text.trim_end());
        let cost = tokens(&section);
        if full || used + cost > budget_tokens {
            full = true;
            bundle.dropped.push(label);
        } else {
            used += cost;
            bundle.text.push_str(&section);
        }
    }
    bundle
}

#[cfg(test)]
mod tests {
    use super::*;
    use pitcrew_core::{Acceptance, CardKind, Contract, Difficulty, Risk};
    use std::fs;

    fn card() -> TaskCard {
        TaskCard {
            id: "C-2".into(),
            title: "Add pagination".into(),
            goal: "Return pages with a cursor".into(),
            context_refs: vec!["prd.md#orders".into()],
            files_in_scope: vec![],
            acceptance: Acceptance {
                commands: vec![],
                criteria: vec!["x".into()],
            },
            difficulty: Difficulty::Routine,
            risk: Risk::Low,
            depends_on: vec!["C-1".into()],
            target: None,
            contracts: vec![Contract {
                kind: "function".into(),
                name: "orders::list".into(),
                shape: "fn list(cursor: Option<Cursor>) -> Page".into(),
            }],
            do_not_change: vec![],
            kind: CardKind::Feature,
            epic: None,
            frozen_tests: vec![],
            backlog_goal: None,
        }
    }

    fn brain() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("summaries")).unwrap();
        fs::write(dir.path().join("conventions.md"), "Use snake_case.").unwrap();
        fs::write(dir.path().join("prd.md"), "Orders have a cursor.").unwrap();
        fs::write(dir.path().join("summaries/C-1.md"), "Added the Order type.").unwrap();
        fs::write(
            dir.path().join("notes.md"),
            "Pagination notes: cursor pages.",
        )
        .unwrap();
        dir
    }

    #[test]
    fn the_order_is_conventions_references_interfaces_summaries_then_hits() {
        let dir = brain();
        let index = Index::build(dir.path(), &[]).unwrap();
        let bundle = build(dir.path(), &index, &card(), 10_000);
        let at = |needle: &str| {
            bundle
                .text
                .find(needle)
                .unwrap_or_else(|| panic!("{needle}"))
        };
        assert!(at("conventions.md") < at("prd.md"));
        assert!(at("prd.md") < at("interfaces"));
        assert!(at("interfaces") < at("summaries/C-1.md"));
        assert!(at("summaries/C-1.md") < at("brain/notes.md"));
        assert_eq!(bundle.dropped.len(), 0);
        // The same inputs give the same text: a cache can rely on the start.
        assert_eq!(build(dir.path(), &index, &card(), 10_000), bundle);
    }

    #[test]
    fn a_small_budget_drops_the_last_items_and_names_them() {
        let dir = brain();
        let index = Index::build(dir.path(), &[]).unwrap();
        let bundle = build(dir.path(), &index, &card(), 25);
        assert!(bundle.text.contains("conventions.md"));
        assert!(!bundle.text.contains("notes.md"));
        assert!(
            bundle.dropped.contains(&"brain/notes.md".to_string()),
            "{:?}",
            bundle.dropped
        );
        assert!(
            bundle.dropped.contains(&"summaries/C-1.md".to_string()),
            "{:?}",
            bundle.dropped
        );
    }

    #[test]
    fn a_missing_brain_gives_an_empty_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        let index = Index::build(&missing, &[]).unwrap();
        let bundle = build(&missing, &index, &card(), 1000);
        assert!(bundle.text.contains("interfaces"));
        assert_eq!(bundle.dropped.len(), 0);
    }
}
