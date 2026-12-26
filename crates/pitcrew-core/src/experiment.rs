//! A live control group: a small share of cards is done the plain way, and the
//! two are compared as results come in, with a test that stays valid however
//! often it is looked at.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::job::Purpose;
use crate::ledger::LedgerEntry;

/// Pairs needed before anything is decided.
const LEAST: usize = 10;
/// The chance of calling an effect that isn't there.
const ALPHA: f64 = 0.05;

/// What is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Metric {
    /// Tokens a card took, every attempt counted. Fewer is better.
    Tokens,
    /// Whether the card passed its checks. More is better.
    Passed,
}

/// A hypothesis written down before the data arrives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Experiment {
    /// What you expect to happen.
    pub hypothesis: String,
    /// What is compared.
    pub metric: Metric,
    /// The smallest difference worth knowing about: a share of the tokens, or
    /// of the pass rate.
    pub min_effect: f64,
    /// The share of eligible cards done the plain way.
    pub control_share: f64,
    /// Give up after this many pairs.
    pub max_pairs: usize,
}

/// Whether `card_id` is in the control group of experiment `id`. The same card
/// always gets the same answer.
#[must_use]
pub fn in_control(id: &str, card_id: &str, share: f64) -> bool {
    // FNV-1a, with a final mix so that similar ids spread out.
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in id.bytes().chain([0]).chain(card_id.bytes()) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
    hash ^= hash >> 33;
    #[allow(clippy::cast_precision_loss)]
    let at = (hash % 10_000) as f64 / 10_000.0;
    at < share
}

/// The label kept with an attempt: experiment, group and size of card.
#[must_use]
pub fn label(id: &str, control: bool, files_in_scope: usize) -> String {
    let group = if control { "control" } else { "treatment" };
    let size = match files_in_scope {
        0..=2 => "small",
        3..=6 => "medium",
        _ => "large",
    };
    format!("{id}:{group}:{size}")
}

/// One card's result.
struct Done {
    control: bool,
    stratum: String,
    ended_ms: u64,
    tokens: f64,
    passed: bool,
}

/// Differences between matched cards, positive when the treatment did better.
#[must_use]
pub fn pairs(entries: &[LedgerEntry], id: &str, metric: Metric) -> Vec<f64> {
    let mut cards: BTreeMap<&str, Done> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.purpose == Purpose::Build) {
        let Some(arm) = &e.arm else { continue };
        let mut parts = arm.split(':');
        if parts.next() != Some(id) {
            continue;
        }
        let (Some(group), Some(size)) = (parts.next(), parts.next()) else {
            continue;
        };
        #[allow(clippy::cast_precision_loss)]
        let tokens = e.tokens().unwrap_or(0) as f64;
        let card = cards.entry(&e.card_id).or_insert_with(|| Done {
            control: group == "control",
            stratum: format!("{}:{:?}:{:?}:{size}", e.cli, e.kind, e.difficulty),
            ended_ms: u64::MAX,
            tokens: 0.0,
            passed: false,
        });
        card.tokens += tokens;
        card.passed |= e.passed();
        // The first try, so that a retry doesn't change who is paired with whom.
        card.ended_ms = card.ended_ms.min(e.ended_ms);
    }
    let mut strata: BTreeMap<String, [Vec<Done>; 2]> = BTreeMap::new();
    for card in cards.into_values() {
        // A card with no token count can't be compared on tokens.
        if metric == Metric::Tokens && card.tokens <= 0.0 {
            continue;
        }
        let side = usize::from(!card.control);
        strata.entry(card.stratum.clone()).or_default()[side].push(card);
    }
    let mut out = Vec::new();
    for [mut control, mut treatment] in strata.into_values() {
        control.sort_by_key(|c| c.ended_ms);
        treatment.sort_by_key(|c| c.ended_ms);
        out.extend(control.iter().zip(&treatment).map(|(c, t)| match metric {
            Metric::Tokens => (c.tokens / t.tokens).ln(),
            Metric::Passed => f64::from(u8::from(t.passed)) - f64::from(u8::from(c.passed)),
        }));
    }
    out
}

/// Where an experiment stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Verdict {
    /// Not enough yet.
    Collecting,
    /// The treatment is better, by about this much.
    Better(f64),
    /// The treatment is worse, by about this much.
    Worse(f64),
    /// Any difference is smaller than the one worth knowing about.
    NoDifference,
    /// The pairs ran out before either could be shown.
    Inconclusive,
}

/// Judges the differences with a mixture sequential probability ratio test.
#[must_use]
pub fn decide(diffs: &[f64], experiment: &Experiment) -> Verdict {
    let gave_up = if diffs.len() >= experiment.max_pairs {
        Verdict::Inconclusive
    } else {
        Verdict::Collecting
    };
    if diffs.len() < LEAST {
        return gave_up;
    }
    #[allow(clippy::cast_precision_loss)]
    let count = diffs.len() as f64;
    let mean = diffs.iter().sum::<f64>() / count;
    let spread = (diffs.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / (count - 1.0)).max(1e-4);
    let effect = match experiment.metric {
        Metric::Tokens => experiment.min_effect.ln_1p(),
        Metric::Passed => experiment.min_effect,
    };
    let mixing = effect * effect;
    let grown = spread + count * mixing;
    let ratio = (spread / grown).sqrt()
        * (count * count * mixing * mean * mean / (2.0 * spread * grown)).exp();
    if ratio >= 1.0 / ALPHA {
        return if mean > 0.0 {
            Verdict::Better(mean)
        } else {
            Verdict::Worse(mean)
        };
    }
    // The values of the true difference the data hasn't ruled out.
    let radius = (2.0 * spread * grown / (count * count * mixing)
        * ((grown / spread).sqrt() / ALPHA).ln())
    .sqrt();
    if mean - radius > -effect && mean + radius < effect {
        return Verdict::NoDifference;
    }
    gave_up
}

#[cfg(test)]
mod tests {
    use super::*;

    fn experiment() -> Experiment {
        Experiment {
            hypothesis: "bundles save tokens".into(),
            metric: Metric::Tokens,
            min_effect: 0.1,
            control_share: 0.1,
            max_pairs: 500,
        }
    }

    /// Differences around `centre`, scattered the same way every time.
    fn around(centre: f64, spread: f64, n: u32) -> Vec<f64> {
        (0..n)
            .map(|i| centre + spread * (f64::from(i * 7 % 11) - 5.0) / 5.0)
            .collect()
    }

    #[test]
    fn a_planted_effect_is_found_and_no_effect_stops_as_no_difference() {
        let e = experiment();
        assert!(matches!(
            decide(&around(0.3, 0.2, 60), &e),
            Verdict::Better(_)
        ));
        assert!(matches!(
            decide(&around(-0.3, 0.2, 60), &e),
            Verdict::Worse(_)
        ));
        assert_eq!(decide(&around(0.0, 0.1, 400), &e), Verdict::NoDifference);
        assert_eq!(decide(&around(0.3, 0.2, 5), &e), Verdict::Collecting);
        let noisy = around(0.02, 3.0, 500);
        assert_eq!(decide(&noisy, &e), Verdict::Inconclusive);
    }

    #[test]
    fn cards_are_split_by_share_and_stay_where_they_are_put() {
        let control = (0..2_000)
            .filter(|i| in_control("e", &format!("C-{i}"), 0.1))
            .count();
        assert!((140..260).contains(&control), "{control}");
        assert_eq!(in_control("e", "C-1", 0.5), in_control("e", "C-1", 0.5));
    }

    #[test]
    fn only_like_cards_are_paired() {
        let entry = |card: &str, group: &str, size: &str, tokens: u64| {
            let mut e = LedgerEntry::blank("agy");
            e.card_id = card.into();
            e.arm = Some(format!("x:{group}:{size}"));
            e.usage.input_tokens = Some(tokens);
            e
        };
        let all = [
            entry("C-1", "control", "small", 200),
            entry("C-2", "treatment", "small", 100),
            entry("C-3", "treatment", "large", 100),
        ];
        let got = pairs(&all, "x", Metric::Tokens);
        assert_eq!(got.len(), 1);
        assert!((got[0] - 2.0_f64.ln()).abs() < 1e-9);
        assert_eq!(pairs(&all, "other", Metric::Tokens).len(), 0);
    }
}
