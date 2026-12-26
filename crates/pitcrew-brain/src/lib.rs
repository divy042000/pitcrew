//! Shared project memory for pitcrew: a work board and short summaries of what
//! finished cards did, kept as plain files every CLI can read.

pub mod bundle;
pub mod docs;
pub mod instructions;
pub mod learned;
pub mod map;
pub mod recipes;
pub mod search;
pub mod skills;

use std::fs;
use std::io;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

/// One line of the work board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardEntry {
    /// The card.
    pub card_id: String,
    /// The card's title.
    pub title: String,
    /// The worker on it.
    pub cli: String,
    /// Where the work stands, such as `running` or `merged`.
    pub status: String,
    /// The job.
    pub job_id: String,
}

/// A brain file named by a card or a search hit, such as `prd.md#orders` or
/// `brain/summaries/C-1.md`. `None` if it doesn't exist or isn't inside the brain.
#[must_use]
pub fn read(brain: &Path, reference: &str) -> Option<String> {
    let reference = reference.strip_prefix("brain/").unwrap_or(reference);
    let file = Path::new(reference.split('#').next()?);
    if !file.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let brain = brain.canonicalize().ok()?;
    // Resolving links keeps a link inside the brain from reaching outside it.
    let path = brain.join(file).canonicalize().ok()?;
    path.starts_with(&brain)
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

/// Writes a file so that a reader never sees half of it.
fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

/// Writes `board.json` in `brain`: who is working on what, sorted by card id.
pub fn write_board(brain: &Path, entries: &[BoardEntry]) -> io::Result<()> {
    let mut sorted = entries.to_vec();
    sorted.sort_by(|a, b| a.card_id.cmp(&b.card_id));
    let text = serde_json::to_string_pretty(&sorted).map_err(io::Error::other)?;
    write_atomically(&brain.join("board.json"), &(text + "\n"))
}

/// Writes `summaries/<card_id>.md` in `brain`.
pub fn write_summary(brain: &Path, card_id: &str, text: &str) -> io::Result<()> {
    let plain = !card_id.is_empty()
        && card_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !plain {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("`{card_id}` can't be used as a summary name"),
        ));
    }
    write_atomically(&brain.join("summaries").join(format!("{card_id}.md")), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(card: &str, status: &str) -> BoardEntry {
        BoardEntry {
            card_id: card.into(),
            title: format!("Title of {card}"),
            cli: "codex".into(),
            status: status.into(),
            job_id: "J".into(),
        }
    }

    #[test]
    fn the_board_is_sorted_and_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        write_board(dir.path(), &[entry("b", "running"), entry("a", "merged")]).unwrap();
        let text = fs::read_to_string(dir.path().join("board.json")).unwrap();
        let read: Vec<BoardEntry> = serde_json::from_str(&text).unwrap();
        assert_eq!(read[0].card_id, "a");
        assert_eq!(read[1].card_id, "b");

        write_board(dir.path(), &[entry("c", "queued")]).unwrap();
        let read: Vec<BoardEntry> =
            serde_json::from_str(&fs::read_to_string(dir.path().join("board.json")).unwrap())
                .unwrap();
        assert_eq!(read.len(), 1);
        assert!(!dir.path().join("board.tmp").exists());
    }

    #[test]
    fn summaries_are_written_and_names_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        write_summary(dir.path(), "C-1", "# done\n").unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("summaries/C-1.md")).unwrap(),
            "# done\n"
        );
        for bad in ["", "../x", "a/b", "a\\b"] {
            assert!(write_summary(dir.path(), bad, "x").is_err(), "{bad:?}");
        }
    }
}
