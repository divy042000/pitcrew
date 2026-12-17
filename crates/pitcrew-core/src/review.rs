//! What a reviewing worker answers, and how the answer is read.

use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// One reviewer's answer about a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    /// The review job that produced this answer.
    pub review_job: Ulid,
    /// The reviewer.
    pub cli: String,
    /// The reviewer's vendor, to show the check was independent.
    pub vendor: String,
    /// Whether the change should be merged.
    pub approve: bool,
    /// Why, in the reviewer's words.
    pub reasons: Vec<String>,
}

/// The line a reviewer ends its answer with.
#[derive(Deserialize)]
struct Verdict {
    approve: bool,
    #[serde(default)]
    reasons: Vec<String>,
}

/// Finds the verdict: the last line of `text` that is JSON like
/// `{"approve": true, "reasons": ["…"]}`. Earlier lines are ignored, so a
/// reviewer may explain itself first.
#[must_use]
pub fn parse_verdict(text: &str) -> Option<(bool, Vec<String>)> {
    text.lines().rev().find_map(|line| {
        let verdict: Verdict = serde_json::from_str(line.trim()).ok()?;
        Some((verdict.approve, verdict.reasons))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_json_line_is_the_verdict() {
        let text = "Looks fine.\n{\"approve\": false, \"reasons\": [\"old\"]}\nmore\n  {\"approve\": true, \"reasons\": [\"ok\", \"tests pass\"]}  \n";
        assert_eq!(
            parse_verdict(text),
            Some((true, vec!["ok".into(), "tests pass".into()]))
        );
    }

    #[test]
    fn reasons_are_optional_and_other_json_is_ignored() {
        assert_eq!(parse_verdict("{\"approve\": false}"), Some((false, vec![])));
        assert_eq!(parse_verdict("{\"ok\": true}"), None);
        assert_eq!(parse_verdict("no verdict here"), None);
        assert_eq!(parse_verdict(""), None);
    }
}
