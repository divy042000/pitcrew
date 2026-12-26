//! How much each kind of work has earned the right to merge by itself.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use ulid::Ulid;

use crate::card::CardKind;
use crate::job::{JobStatus, Purpose};
use crate::ledger::LedgerEntry;

/// Merges needed before a kind is suggested for L2.
pub const MIN_MERGED: usize = 20;
/// The share of merges that must be clean, in percent.
pub const MIN_CLEAN_PERCENT: usize = 95;

/// The record of one kind of card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trust {
    /// The kind.
    pub kind: CardKind,
    /// Changes merged.
    pub merged: usize,
    /// Merged changes nobody flagged afterwards.
    pub clean: usize,
    /// Whether the record is good enough to suggest L2: enough merges, nearly
    /// all clean, and none of the latest [`MIN_MERGED`] flagged.
    pub ready: bool,
}

/// Trust by kind, for the kinds that have at least one merge. `flagged` holds
/// the jobs a person marked as wrongly merged.
#[must_use]
pub fn trust(entries: &[LedgerEntry], flagged: &BTreeSet<Ulid>) -> Vec<Trust> {
    let mut by_kind: BTreeMap<CardKind, Vec<&LedgerEntry>> = BTreeMap::new();
    for entry in entries
        .iter()
        .filter(|e| e.status == JobStatus::Merged && e.purpose != Purpose::Review)
    {
        if let Some(kind) = entry.kind {
            by_kind.entry(kind).or_default().push(entry);
        }
    }
    by_kind
        .into_iter()
        .map(|(kind, mut merged)| {
            merged.sort_by_key(|e| e.ended_ms);
            let bad = |e: &&LedgerEntry| flagged.contains(&e.job_id);
            let clean = merged.iter().filter(|e| !bad(e)).count();
            let latest_clean = merged.iter().rev().take(MIN_MERGED).all(|e| !bad(e));
            Trust {
                kind,
                merged: merged.len(),
                clean,
                ready: merged.len() >= MIN_MERGED
                    && clean * 100 >= merged.len() * MIN_CLEAN_PERCENT
                    && latest_clean,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{Difficulty, Risk};
    use crate::event::Usage;

    fn merged(kind: CardKind, at: u64) -> LedgerEntry {
        LedgerEntry {
            job_id: Ulid::generate(),
            card_id: format!("c{at}"),
            cli: "codex".into(),
            model: None,
            difficulty: Some(Difficulty::Routine),
            risk: Some(Risk::Low),
            attempt: 1,
            status: JobStatus::Merged,
            error: None,
            usage: Usage::default(),
            checked: true,
            ended_ms: at,
            pauses: 0,
            kind: Some(kind),
            role: None,
            purpose: Purpose::Build,
            ..LedgerEntry::blank("x")
        }
    }

    #[test]
    fn twenty_clean_merges_make_a_kind_ready() {
        let entries: Vec<LedgerEntry> = (0..20).map(|i| merged(CardKind::Tests, i)).collect();
        let rows = trust(&entries, &BTreeSet::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].merged, rows[0].clean, rows[0].ready),
            (20, 20, true)
        );
        // Nineteen isn't enough.
        let rows = trust(&entries[..19], &BTreeSet::new());
        assert!(!rows[0].ready);
    }

    #[test]
    fn one_flag_among_the_latest_merges_stops_it() {
        let entries: Vec<LedgerEntry> = (0..21).map(|i| merged(CardKind::Docs, i)).collect();
        let flagged = BTreeSet::from([entries[20].job_id]);
        let rows = trust(&entries, &flagged);
        assert_eq!(
            (rows[0].merged, rows[0].clean, rows[0].ready),
            (21, 20, false)
        );
        // Once twenty clean merges follow the flag, it no longer blocks.
        let mut more = entries.clone();
        more.extend((21..41).map(|i| merged(CardKind::Docs, i)));
        let rows = trust(&more, &flagged);
        assert!(rows[0].ready);
    }

    #[test]
    fn a_poor_record_is_not_ready_even_if_the_latest_are_clean() {
        let entries: Vec<LedgerEntry> = (0..40).map(|i| merged(CardKind::Fix, i)).collect();
        let flagged: BTreeSet<Ulid> = entries[..10].iter().map(|e| e.job_id).collect();
        let rows = trust(&entries, &flagged);
        assert_eq!((rows[0].clean, rows[0].ready), (30, false));
    }
}
