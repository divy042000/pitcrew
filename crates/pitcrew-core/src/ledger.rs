//! One record per attempt, and what can be learned from them.
//!
//! The measure that matters is usage per accepted task: every attempt on a card
//! counts towards it, including the ones that failed.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use ulid::Ulid;

use crate::card::{CardKind, Difficulty, Risk};
use crate::event::{ErrorCode, Usage};
use crate::job::{JobStatus, Purpose};

/// What happened in one attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerEntry {
    /// The attempt.
    pub job_id: Ulid,
    /// The card.
    pub card_id: String,
    /// Worker name.
    pub cli: String,
    /// Model, when one was chosen.
    pub model: Option<String>,
    /// Card difficulty, if the card could be read.
    pub difficulty: Option<Difficulty>,
    /// Card risk, if the card could be read.
    pub risk: Option<Risk>,
    /// 1 for the first try.
    pub attempt: u32,
    /// How it ended.
    pub status: JobStatus,
    /// Kind of failure, if it failed.
    pub error: Option<ErrorCode>,
    /// Resources used.
    pub usage: Usage,
    /// Whether the card's commands were run.
    pub checked: bool,
    /// When it ended, or was merged.
    pub ended_ms: u64,
    /// Times a usage limit paused it.
    #[serde(default)]
    pub pauses: u32,
    /// The card's kind, if the card could be read.
    #[serde(default)]
    pub kind: Option<CardKind>,
    /// The org-chart role it ran as.
    #[serde(default)]
    pub role: Option<String>,
    /// Why the job was started.
    #[serde(default)]
    pub purpose: Purpose,
    /// When the worker began, milliseconds since the Unix epoch.
    #[serde(default)]
    pub started_ms: Option<u64>,
    /// The usage meter before the run, as a share of the window.
    #[serde(default)]
    pub meter_before: Option<f64>,
    /// The usage meter after it.
    #[serde(default)]
    pub meter_after: Option<f64>,
    /// The experiment arm, when the card was part of one.
    #[serde(default)]
    pub arm: Option<String>,
    /// Files read outside the context bundle, per file in it.
    #[serde(default)]
    pub exploration: Option<f64>,
    /// Whether the worker continued an earlier card's session.
    #[serde(default)]
    pub warm: bool,
}

impl LedgerEntry {
    /// An entry for `cli` with nothing measured yet.
    #[must_use]
    pub fn blank(cli: &str) -> Self {
        Self {
            job_id: Ulid::nil(),
            card_id: String::new(),
            cli: cli.to_string(),
            model: None,
            difficulty: None,
            risk: None,
            attempt: 1,
            status: JobStatus::Succeeded,
            error: None,
            usage: Usage::default(),
            checked: false,
            ended_ms: 0,
            pauses: 0,
            kind: None,
            role: None,
            purpose: Purpose::default(),
            started_ms: None,
            meter_before: None,
            meter_after: None,
            arm: None,
            exploration: None,
            warm: false,
        }
    }

    /// The worker's change passed the card's checks.
    #[must_use]
    pub fn passed(&self) -> bool {
        matches!(
            self.status,
            JobStatus::Succeeded | JobStatus::Approved | JobStatus::Rejected | JobStatus::Merged
        )
    }

    /// The change was taken into the user's branch.
    #[must_use]
    pub fn accepted(&self) -> bool {
        self.status == JobStatus::Merged
    }

    /// Input and output tokens, if the CLI reported either.
    #[must_use]
    pub fn tokens(&self) -> Option<u64> {
        let Usage {
            input_tokens,
            output_tokens,
            ..
        } = self.usage;
        (input_tokens.is_some() || output_tokens.is_some()).then(|| {
            input_tokens
                .unwrap_or(0)
                .saturating_add(output_tokens.unwrap_or(0))
        })
    }
}

/// Totals for one worker, model and difficulty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// Worker name.
    pub cli: String,
    /// Model, when one was chosen.
    pub model: Option<String>,
    /// Card difficulty.
    pub difficulty: Option<String>,
    /// Attempts that ran to an end. Cancelled ones aren't the worker's doing.
    pub attempts: u64,
    /// Attempts whose change passed the checks.
    pub passed: u64,
    /// Attempts whose change was merged.
    pub accepted: u64,
    /// Median tokens spent per merged card, counting every attempt on it.
    /// Absent unless every one of those attempts reported its tokens.
    pub tokens_per_accepted: Option<u64>,
}

/// Of the last `window` cards of `kind` that started at `role`, the share that
/// needed another role later. A card started at the role that ran its first build
/// attempt. `None` until `window` such cards exist.
#[must_use]
pub fn escalation_rate(
    entries: &[LedgerEntry],
    role: &str,
    kind: CardKind,
    window: usize,
) -> Option<f64> {
    let mut by_card: BTreeMap<&str, Vec<&LedgerEntry>> = BTreeMap::new();
    for entry in entries
        .iter()
        .filter(|e| e.purpose == Purpose::Build && e.kind == Some(kind))
    {
        by_card.entry(&entry.card_id).or_default().push(entry);
    }
    let mut started: Vec<(u64, bool)> = by_card
        .values()
        .filter_map(|attempts| {
            let first = attempts.iter().min_by_key(|e| e.attempt)?;
            (first.role.as_deref() == Some(role)).then(|| {
                let moved = attempts.iter().any(|e| e.role.as_deref() != Some(role));
                (first.ended_ms, moved)
            })
        })
        .collect();
    if window == 0 || started.len() < window {
        return None;
    }
    started.sort_unstable();
    let recent = started.split_off(started.len() - window);
    let moved = recent.iter().filter(|(_, moved)| *moved).count();
    #[allow(clippy::cast_precision_loss)]
    Some(moved as f64 / window as f64)
}

/// Worker, model and difficulty.
type Group = (String, Option<String>, Option<String>);

/// Groups entries by worker, model and difficulty. A card's whole cost is
/// credited to the attempt that was merged.
#[must_use]
pub fn summarize(entries: &[LedgerEntry]) -> Vec<Row> {
    // Reviews and test-writing jobs aren't attempts at the card itself.
    let entries: Vec<&LedgerEntry> = entries
        .iter()
        .filter(|e| e.purpose == Purpose::Build)
        .collect();
    let mut card_tokens: HashMap<&str, Option<u64>> = HashMap::new();
    for entry in &entries {
        let total = card_tokens.entry(&entry.card_id).or_insert(Some(0));
        *total = total.zip(entry.tokens()).map(|(a, b)| a.saturating_add(b));
    }

    let mut rows: BTreeMap<Group, (Row, Vec<Option<u64>>)> = BTreeMap::new();
    for entry in entries {
        let difficulty = entry
            .difficulty
            .and_then(|d| serde_json::to_value(d).ok())
            .and_then(|v| v.as_str().map(str::to_string));
        let key = (entry.cli.clone(), entry.model.clone(), difficulty.clone());
        let (row, costs) = rows.entry(key).or_insert_with(|| {
            let row = Row {
                cli: entry.cli.clone(),
                model: entry.model.clone(),
                difficulty,
                attempts: 0,
                passed: 0,
                accepted: 0,
                tokens_per_accepted: None,
            };
            (row, Vec::new())
        });
        if entry.status != JobStatus::Cancelled {
            row.attempts += 1;
        }
        row.passed += u64::from(entry.passed());
        if entry.accepted() {
            row.accepted += 1;
            costs.push(card_tokens.get(entry.card_id.as_str()).copied().flatten());
        }
    }
    rows.into_values()
        .map(|(mut row, costs)| {
            row.tokens_per_accepted = median(costs);
            row
        })
        .collect()
}

/// The middle value; `None` if there are none or any is unknown.
/// Tokens a card of this difficulty is expected to use at this role: the median
/// over earlier attempts that reported tokens. `None` with no such attempts.
#[must_use]
pub fn expected_tokens(entries: &[LedgerEntry], role: &str, difficulty: Difficulty) -> Option<u64> {
    let mut seen: Vec<u64> = entries
        .iter()
        .filter(|e| e.purpose == Purpose::Build)
        .filter(|e| e.role.as_deref() == Some(role) && e.difficulty == Some(difficulty))
        .filter_map(LedgerEntry::tokens)
        .collect();
    seen.sort_unstable();
    let middle = seen.len() / 2;
    let upper = *seen.get(middle)?;
    if seen.len() % 2 == 1 {
        return Some(upper);
    }
    let lower = *seen.get(middle.checked_sub(1)?)?;
    Some(lower + (upper - lower) / 2)
}

/// How one staff entry (a CLI and model) has done at a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaffRecord {
    /// Attempts whose change passed the checks.
    pub passes: u64,
    /// Attempts whose change didn't.
    pub fails: u64,
    /// Tokens an attempt usually used, if any attempt reported them.
    pub median_tokens: Option<u64>,
}

/// The record of `cli` with `model` at `role`. Cancelled attempts aren't counted:
/// they aren't the worker's doing.
#[must_use]
pub fn staff_record(entries: &[LedgerEntry], role: &str, cli: &str, model: &str) -> StaffRecord {
    let mine: Vec<&LedgerEntry> = entries
        .iter()
        .filter(|e| e.purpose == Purpose::Build && e.status != JobStatus::Cancelled)
        .filter(|e| e.role.as_deref() == Some(role) && e.cli == cli)
        .filter(|e| e.model.as_deref() == Some(model))
        .collect();
    let passes = mine.iter().filter(|e| e.passed()).count() as u64;
    StaffRecord {
        passes,
        fails: mine.len() as u64 - passes,
        median_tokens: median(mine.iter().map(|e| e.tokens()).collect()),
    }
}

fn median(values: Vec<Option<u64>>) -> Option<u64> {
    let mut known: Vec<u64> = values.into_iter().collect::<Option<_>>()?;
    known.sort_unstable();
    let middle = known.len() / 2;
    let upper = *known.get(middle)?;
    if known.len() % 2 == 1 {
        return Some(upper);
    }
    let lower = *known.get(middle.checked_sub(1)?)?;
    Some(lower + (upper - lower) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(card: &str, cli: &str, status: JobStatus, tokens: Option<u64>) -> LedgerEntry {
        LedgerEntry {
            job_id: Ulid::nil(),
            card_id: card.into(),
            cli: cli.into(),
            model: None,
            difficulty: Some(Difficulty::Routine),
            risk: Some(Risk::Low),
            attempt: 1,
            status,
            error: None,
            usage: Usage {
                input_tokens: tokens,
                ..Usage::default()
            },
            checked: true,
            ended_ms: 0,
            pauses: 0,
            kind: None,
            role: None,
            purpose: Purpose::default(),
            ..LedgerEntry::blank("x")
        }
    }

    fn at(card: &str, role: &str, attempt: u32, ended_ms: u64) -> LedgerEntry {
        LedgerEntry {
            role: Some(role.into()),
            kind: Some(CardKind::Feature),
            attempt,
            ended_ms,
            ..entry(card, "agy", JobStatus::Merged, None)
        }
    }

    #[test]
    fn escalation_rate_needs_a_full_window_and_counts_moves_up() {
        let mut entries: Vec<LedgerEntry> = (0..19)
            .map(|i| at(&format!("c{i}"), "sde1", 1, i))
            .collect();
        assert_eq!(
            escalation_rate(&entries, "sde1", CardKind::Feature, 20),
            None
        );

        entries.push(at("c19", "sde1", 1, 19));
        assert_eq!(
            escalation_rate(&entries, "sde1", CardKind::Feature, 20),
            Some(0.0)
        );
        // Seven of the twenty needed the next level.
        for i in 0..7 {
            entries.push(at(&format!("c{i}"), "sde2", 2, 100 + i));
        }
        assert_eq!(
            escalation_rate(&entries, "sde1", CardKind::Feature, 20),
            Some(0.35)
        );
        // Another kind of card, or another starting role, is counted apart.
        assert_eq!(escalation_rate(&entries, "sde1", CardKind::Docs, 20), None);
        assert_eq!(
            escalation_rate(&entries, "sde2", CardKind::Feature, 20),
            None
        );
    }

    #[test]
    fn escalation_rate_looks_only_at_the_latest_cards() {
        // The first ten cards all escalated; the latest twenty never did.
        let mut entries = Vec::new();
        for i in 0..10 {
            entries.push(at(&format!("old{i}"), "sde1", 1, i));
            entries.push(at(&format!("old{i}"), "sde2", 2, i));
        }
        for i in 0..20 {
            entries.push(at(&format!("new{i}"), "sde1", 1, 1_000 + i));
        }
        assert_eq!(
            escalation_rate(&entries, "sde1", CardKind::Feature, 20),
            Some(0.0)
        );
    }

    #[test]
    fn failed_attempts_count_towards_the_cost_of_the_merged_card() {
        let rows = summarize(&[
            entry("C-1", "agy", JobStatus::Failed, Some(100)),
            entry("C-1", "codex", JobStatus::Merged, Some(300)),
            entry("C-2", "codex", JobStatus::Merged, Some(200)),
            entry("C-3", "codex", JobStatus::Cancelled, Some(5)),
        ]);
        let [agy, codex] = rows.as_slice() else {
            panic!("{rows:?}");
        };
        assert_eq!((agy.attempts, agy.passed, agy.accepted), (1, 0, 0));
        assert_eq!(agy.tokens_per_accepted, None);
        assert_eq!((codex.attempts, codex.passed, codex.accepted), (2, 2, 2));
        assert_eq!(codex.tokens_per_accepted, Some(300));
    }

    #[test]
    fn an_unreported_attempt_makes_the_card_cost_unknown() {
        let rows = summarize(&[
            entry("C-1", "codex", JobStatus::Failed, None),
            entry("C-1", "codex", JobStatus::Merged, Some(300)),
        ]);
        assert_eq!(rows[0].tokens_per_accepted, None);
    }
}
