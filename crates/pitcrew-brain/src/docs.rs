//! The plan documents principals write: the PRD, epics and decisions.

use std::io;
use std::path::Path;

/// Longest document, in characters.
pub const MAX_CHARS: usize = 100_000;

/// Why a document wasn't written.
#[derive(Debug, thiserror::Error)]
pub enum DocError {
    /// The path isn't one a principal may write.
    #[error(
        "`{0}` can't be written here: use prd.md, epics/<id>.md or decisions/<NNNN>-<slug>.md (charter.md is the founder's)"
    )]
    Path(String),
    /// The text is too long.
    #[error("a document may hold at most {MAX_CHARS} characters")]
    TooLong,
    /// The file couldn't be written.
    #[error("couldn't write the document: {0}")]
    Io(#[from] io::Error),
}

fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Whether a principal may write `path` in the brain.
#[must_use]
pub fn allowed(path: &str) -> bool {
    if path == "prd.md" {
        return true;
    }
    if let Some(name) = path
        .strip_prefix("epics/")
        .and_then(|n| n.strip_suffix(".md"))
    {
        return plain(name);
    }
    if let Some(name) = path
        .strip_prefix("decisions/")
        .and_then(|n| n.strip_suffix(".md"))
    {
        let (number, slug) = name.split_once('-').unwrap_or_default();
        return number.len() == 4 && number.chars().all(|c| c.is_ascii_digit()) && plain(slug);
    }
    false
}

/// Writes a plan document to `path` in `brain`.
pub fn write_doc(brain: &Path, path: &str, text: &str) -> Result<(), DocError> {
    if !allowed(path) {
        return Err(DocError::Path(path.to_string()));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(DocError::TooLong);
    }
    crate::write_atomically(&brain.join(path), text)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_plan_documents_are_allowed() {
        for ok in [
            "prd.md",
            "epics/orders.md",
            "epics/a_b-1.md",
            "decisions/0001-use-sqlite.md",
        ] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in [
            "charter.md",
            "conventions.md",
            "../x.md",
            "epics/../charter.md",
            "epics/a/b.md",
            "epics/.md",
            "decisions/1-x.md",
            "decisions/0001-.md",
            "decisions/0001.md",
            "prd.md/x",
            "summaries/C-1.md",
            "",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }

    #[test]
    fn a_document_is_written_whole_and_too_long_ones_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        write_doc(dir.path(), "epics/orders.md", "# Orders\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("epics/orders.md")).unwrap(),
            "# Orders\n"
        );
        assert!(matches!(
            write_doc(dir.path(), "prd.md", &"x".repeat(MAX_CHARS + 1)),
            Err(DocError::TooLong)
        ));
        assert!(matches!(
            write_doc(dir.path(), "charter.md", "x"),
            Err(DocError::Path(_))
        ));
        assert!(!dir.path().join("charter.md").exists());
    }
}
