//! Measuring what each model costs, from your own runs: how far a job moved the
//! usage meter, and what it costs just to start a worker.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::event::Usage;
use crate::ledger::LedgerEntry;

/// What a cached input token costs next to a new one.
pub const CACHE_COST: f64 = 0.1;
/// What an output token costs next to an input token.
pub const OUTPUT_COST: f64 = 5.0;
/// Fewer samples than this make a weight low confidence.
const ENOUGH: usize = 8;
/// A worker is kept warm when starting one costs more than this share of a card.
const OVERHEAD_SHARE: f64 = 0.25;

/// A run's size in input-token units.
#[must_use]
pub fn units(usage: &Usage) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let count = |n: Option<u64>| n.unwrap_or(0) as f64;
    count(usage.input_tokens)
        + CACHE_COST * count(usage.cache_read_tokens)
        + OUTPUT_COST * count(usage.output_tokens)
}

/// One stretch of the meter: what each model used while it moved by `delta`.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// Millions of input-token units by model.
    pub units: BTreeMap<String, f64>,
    /// How far the meter moved, as a share of the window.
    pub delta: f64,
}

/// What one model's usage does to the meter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Weight {
    /// Model name, or `default`.
    pub model: String,
    /// Share of the window used by a million input-token units.
    pub per_million: f64,
    /// Standard error of `per_million`, when it can be estimated.
    pub error: Option<f64>,
    /// Samples the model appears in.
    pub samples: usize,
    /// Too few samples or too wide an error to rely on.
    pub low_confidence: bool,
}

/// Samples for `cli` from the ledger. Attempts that ran at the same time share
/// one sample, so their models split the movement between them.
#[must_use]
pub fn samples(entries: &[LedgerEntry], cli: &str) -> Vec<Sample> {
    let mut runs: Vec<(u64, u64, f64, f64, String, f64)> = entries
        .iter()
        .filter(|e| e.cli == cli)
        .filter_map(|e| {
            Some((
                e.started_ms?,
                e.ended_ms,
                e.meter_before?,
                e.meter_after?,
                e.model.clone().unwrap_or_else(|| "default".into()),
                units(&e.usage) / 1_000_000.0,
            ))
        })
        .collect();
    runs.sort_by_key(|r| r.0);
    let mut out = Vec::new();
    let mut group: Option<(u64, f64, f64, BTreeMap<String, f64>)> = None;
    for (start, end, before, after, model, size) in runs {
        match &mut group {
            Some((until, _, last, used)) if start <= *until => {
                *until = (*until).max(end);
                *last = last.max(after);
                *used.entry(model).or_default() += size;
            }
            _ => {
                out.extend(group.take().and_then(close));
                group = Some((end, before, after, BTreeMap::from([(model, size)])));
            }
        }
    }
    out.extend(group.and_then(close));
    out
}

/// A finished group, unless the window reset while it ran.
fn close((_, before, after, units): (u64, f64, f64, BTreeMap<String, f64>)) -> Option<Sample> {
    let delta = after - before;
    (delta >= 0.0 && units.values().any(|u| *u > 0.0)).then_some(Sample { units, delta })
}

/// Fits a non-negative weight per model by least squares. Samples far off the
/// fit, such as windows where you also used the CLI yourself, count for less.
#[must_use]
pub fn fit(samples: &[Sample]) -> Vec<Weight> {
    let mut models: Vec<&String> = samples.iter().flat_map(|s| s.units.keys()).collect();
    models.sort();
    models.dedup();
    let x: Vec<Vec<f64>> = samples
        .iter()
        .map(|s| {
            models
                .iter()
                .map(|m| s.units.get(*m).copied().unwrap_or(0.0))
                .collect()
        })
        .collect();
    let y: Vec<f64> = samples.iter().map(|s| s.delta).collect();
    let mut trust = vec![1.0; samples.len()];
    let mut w = vec![0.0; models.len()];
    for _ in 0..4 {
        w = descend(&x, &y, &trust, w);
        let off: Vec<f64> = x
            .iter()
            .zip(&y)
            .map(|(row, y)| (y - dot(row, &w)).abs())
            .collect();
        let mut sorted = off.clone();
        sorted.sort_by(f64::total_cmp);
        // Never so small that rounding in the meter counts as an outlier.
        let spread = (sorted.get(sorted.len() / 2).copied().unwrap_or(0.0) * 1.48).max(0.002);
        trust = off
            .iter()
            .map(|r| (1.345 * spread / r.max(1e-12)).min(1.0))
            .collect();
    }
    let errors = errors(&x, &y, &trust, &w);
    models
        .iter()
        .enumerate()
        .map(|(i, model)| {
            let used = x.iter().filter(|row| row[i] > 0.0).count();
            let per_million = w[i];
            let error = errors.as_ref().map(|e| e[i]);
            Weight {
                model: (*model).clone(),
                per_million,
                error,
                samples: used,
                low_confidence: used < ENOUGH || error.is_none_or(|e| e > per_million / 2.0),
            }
        })
        .collect()
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Coordinate descent, keeping every weight at zero or above.
fn descend(x: &[Vec<f64>], y: &[f64], trust: &[f64], mut w: Vec<f64>) -> Vec<f64> {
    for _ in 0..2_000 {
        for i in 0..w.len() {
            let (mut up, mut down) = (0.0, 0.0);
            for ((row, y), t) in x.iter().zip(y).zip(trust) {
                up += t * row[i] * (y - dot(row, &w) + row[i] * w[i]);
                down += t * row[i] * row[i];
            }
            if down > 0.0 {
                w[i] = (up / down).max(0.0);
            }
        }
    }
    w
}

// Short names here are the usual ones for least squares.
/// Standard errors from the inverse of the weighted normal matrix, if there are
/// more samples than models and the models can be told apart.
#[allow(clippy::many_single_char_names)]
fn errors(x: &[Vec<f64>], y: &[f64], trust: &[f64], w: &[f64]) -> Option<Vec<f64>> {
    let (n, p) = (x.len(), w.len());
    if n <= p {
        return None;
    }
    let mut a = vec![vec![0.0; 2 * p]; p];
    for (i, row) in a.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().take(p).enumerate() {
            *cell = x.iter().zip(trust).map(|(r, t)| t * r[i] * r[j]).sum();
        }
        row[p + i] = 1.0;
    }
    for col in 0..p {
        let pivot = (col..p).max_by(|a1, b| a[*a1][col].abs().total_cmp(&a[*b][col].abs()))?;
        a.swap(col, pivot);
        let lead = a[col][col];
        if lead.abs() < 1e-12 {
            return None;
        }
        a[col].iter_mut().for_each(|v| *v /= lead);
        let top = a[col].clone();
        for (i, row) in a.iter_mut().enumerate() {
            if i != col {
                let by = row[col];
                row.iter_mut().zip(&top).for_each(|(v, t)| *v -= by * t);
            }
        }
    }
    let left: f64 = x
        .iter()
        .zip(y)
        .zip(trust)
        .map(|((r, y), t)| t * (y - dot(r, w)).powi(2))
        .sum();
    #[allow(clippy::cast_precision_loss)]
    let variance = left / (n - p) as f64;
    Some(
        (0..p)
            .map(|i| (variance * a[i][p + i]).max(0.0).sqrt())
            .collect(),
    )
}

/// What it costs to start one worker and have it do nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Overhead {
    /// Worker name.
    pub cli: String,
    /// Model, when one was chosen.
    pub model: Option<String>,
    /// The CLI's version when measured.
    pub version: Option<String>,
    /// Median input and output tokens, cached ones included.
    pub tokens: u64,
    /// Median movement of the meter, if the CLI has one.
    pub meter: Option<f64>,
    /// Runs measured.
    pub runs: u32,
    /// When, in milliseconds since the Unix epoch.
    pub at_ms: u64,
}

/// Whether reusing a session is worth it for a card expected to use
/// `card_tokens`, given what starting a fresh worker costs.
#[must_use]
pub fn prefer_warm(startup_tokens: u64, card_tokens: u64) -> bool {
    #[allow(clippy::cast_precision_loss)]
    let (startup, card) = (startup_tokens as f64, card_tokens as f64);
    startup > OVERHEAD_SHARE * card
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(a: f64, b: f64, delta: f64) -> Sample {
        let units = [("a", a), ("b", b)]
            .into_iter()
            .filter(|(_, u)| *u > 0.0)
            .map(|(m, u)| (m.to_string(), u))
            .collect();
        Sample { units, delta }
    }

    #[test]
    fn known_weights_are_recovered_and_an_outlier_counts_for_little() {
        let (wa, wb) = (0.08, 0.02);
        let mut data: Vec<Sample> = (1..=20)
            .map(|i| {
                let (a, b) = (f64::from(i % 5), f64::from((i * 3) % 7));
                sample(a, b, wa * a + wb * b)
            })
            .collect();
        // A window where the CLI was also used by hand.
        data.push(sample(1.0, 1.0, 0.9));
        let weights = fit(&data);
        assert!((weights[0].per_million - wa).abs() < 0.005, "{weights:?}");
        assert!((weights[1].per_million - wb).abs() < 0.005, "{weights:?}");
        assert!(!weights[0].low_confidence, "{weights:?}");
    }

    #[test]
    fn few_samples_are_low_confidence() {
        let weights = fit(&[sample(1.0, 0.0, 0.1)]);
        assert!(weights[0].low_confidence);
        assert_eq!(weights[0].error, None);
        assert_eq!(fit(&[]).len(), 0);
    }

    #[test]
    fn runs_that_overlap_share_one_sample() {
        let entry = |model: &str, start: u64, end: u64, before: f64, after: f64| {
            let mut e = LedgerEntry::blank("agy");
            e.model = Some(model.into());
            e.started_ms = Some(start);
            e.ended_ms = end;
            e.meter_before = Some(before);
            e.meter_after = Some(after);
            e.usage.input_tokens = Some(1_000_000);
            e
        };
        let all = [
            entry("a", 0, 10, 0.1, 0.2),
            entry("b", 5, 15, 0.1, 0.3),
            entry("a", 20, 30, 0.3, 0.4),
            // The window reset during this one.
            entry("a", 40, 50, 0.9, 0.1),
        ];
        let got = samples(&all, "agy");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].units.len(), 2);
        assert!((got[0].delta - 0.2).abs() < 1e-9);
        assert_eq!(samples(&all, "codex").len(), 0);
    }

    #[test]
    fn a_costly_start_makes_a_warm_session_worth_it() {
        assert!(prefer_warm(6_000, 20_000));
        assert!(!prefer_warm(5_000, 20_000));
    }
}
