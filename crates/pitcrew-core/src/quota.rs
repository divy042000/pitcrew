//! An estimate of how much of each CLI's usage window is left.
//!
//! No CLI says how much allowance remains, so pitcrew learns it: it counts what
//! it sends in a window and notes the count each time the CLI says the limit
//! was reached. Until the first limit it can't know, so it lets work start; a
//! limit only pauses a job.

use serde::{Deserialize, Serialize};

use crate::event::Usage;

/// How long a window lasts unless told otherwise: five hours.
pub const DEFAULT_LENGTH_MS: u64 = 5 * 60 * 60 * 1000;
/// Most limit hits kept.
const MAX_SAMPLES: usize = 20;

/// Usage of one CLI in its current window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// The CLI.
    pub cli: String,
    /// How long a window lasts.
    pub length_ms: u64,
    /// When this window began, in milliseconds since the epoch.
    pub started_ms: u64,
    /// Weighted tokens used in this window.
    pub used: f64,
    /// `used` at each limit hit, newest last.
    pub limit_samples: Vec<f64>,
    /// When the CLI said the limit resets, if it said.
    pub resets_at_ms: Option<u64>,
}

impl Window {
    /// A window that starts at `now`.
    #[must_use]
    pub fn new(cli: &str, length_ms: u64, now: u64) -> Self {
        Self {
            cli: cli.to_string(),
            length_ms,
            started_ms: now,
            used: 0.0,
            limit_samples: Vec::new(),
            resets_at_ms: None,
        }
    }

    /// When the window ends: the CLI's own reset time if it gave one, else the
    /// length after the start.
    #[must_use]
    pub fn ends_ms(&self) -> u64 {
        self.resets_at_ms
            .unwrap_or_else(|| self.started_ms.saturating_add(self.length_ms))
    }

    /// Starts a new window when the old one has ended.
    pub fn roll(&mut self, now: u64) {
        if now >= self.ends_ms() {
            self.started_ms = now;
            self.used = 0.0;
            self.resets_at_ms = None;
        }
    }

    /// Counts tokens used.
    pub fn record(&mut self, weighted_tokens: f64, now: u64) {
        self.roll(now);
        self.used += weighted_tokens.max(0.0);
    }

    /// Notes that the CLI said its limit was reached.
    pub fn limit_hit(&mut self, now: u64, resets_at_ms: Option<u64>) {
        self.roll(now);
        if self.used > 0.0 {
            self.limit_samples.push(self.used);
            let extra = self.limit_samples.len().saturating_sub(MAX_SAMPLES);
            self.limit_samples.drain(..extra);
        }
        self.resets_at_ms = resets_at_ms;
    }

    /// The estimated allowance: the median of the limit hits. `None` before the
    /// first one.
    #[must_use]
    pub fn allowance(&self) -> Option<f64> {
        if self.limit_samples.is_empty() {
            return None;
        }
        let mut sorted = self.limit_samples.clone();
        sorted.sort_by(f64::total_cmp);
        let middle = sorted.len() / 2;
        if sorted.len() % 2 == 1 {
            sorted.get(middle).copied()
        } else {
            let low = sorted.get(middle - 1).copied()?;
            let high = sorted.get(middle).copied()?;
            Some(f64::midpoint(low, high))
        }
    }

    /// Whether a card expected to use `cost` may start, keeping `margin` of the
    /// allowance unused, and `reserve` as well (the share held back for the
    /// founder's own work).
    #[must_use]
    pub fn may_start(&self, cost: f64, margin: f64, reserve: f64) -> bool {
        match self.allowance() {
            None => true,
            Some(allowance) => self.used + cost <= allowance * (1.0 - margin - reserve),
        }
    }
}

/// Weighted tokens for a run: uncached input counts once, cached input a tenth,
/// output five times, all times the model's `weight`.
#[must_use]
// Token counts are far below the 2^52 an f64 holds exactly.
#[allow(clippy::cast_precision_loss)]
pub fn weigh(usage: &Usage, weight: f64) -> f64 {
    let input = usage.input_tokens.unwrap_or(0) as f64;
    let cached = usage.cache_read_tokens.unwrap_or(0) as f64;
    let output = usage.output_tokens.unwrap_or(0) as f64;
    // Some CLIs count cached tokens inside the input count, some beside it. Cached
    // tokens can't outnumber the input they are part of, so when they do (real
    // Antigravity runs report 19366 input beside 30981 cached) they are beside it.
    let uncached = if cached > input {
        input
    } else {
        input - cached
    };
    (uncached + 0.1 * cached + 5.0 * output) * weight
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 60 * 60 * 1000;

    fn window() -> Window {
        Window::new("codex", 5 * H, 1_000)
    }

    #[test]
    fn a_window_rolls_over_when_it_ends() {
        let mut w = window();
        w.record(100.0, 2_000);
        assert!((w.used - 100.0).abs() < f64::EPSILON);
        w.roll(1_000 + 5 * H - 1);
        assert!((w.used - 100.0).abs() < f64::EPSILON, "not ended yet");
        w.record(7.0, 1_000 + 5 * H);
        assert!((w.used - 7.0).abs() < f64::EPSILON);
        assert_eq!(w.started_ms, 1_000 + 5 * H);
    }

    #[test]
    fn the_cli_s_own_reset_time_ends_the_window() {
        let mut w = window();
        w.record(50.0, 2_000);
        w.limit_hit(3_000, Some(10_000));
        assert_eq!(w.ends_ms(), 10_000);
        w.roll(9_999);
        assert!((w.used - 50.0).abs() < f64::EPSILON);
        w.roll(10_000);
        assert!(w.used.abs() < f64::EPSILON);
        assert_eq!(w.resets_at_ms, None);
    }

    #[test]
    fn the_allowance_is_the_median_of_the_hits() {
        let mut w = window();
        assert_eq!(w.allowance(), None);
        for used in [300.0, 100.0, 200.0] {
            w.used = used;
            w.limit_hit(2_000, None);
        }
        assert_eq!(w.allowance(), Some(200.0));
        w.used = 400.0;
        w.limit_hit(2_000, None);
        assert_eq!(w.allowance(), Some(250.0));
    }

    #[test]
    fn only_the_newest_twenty_hits_are_kept() {
        let mut w = window();
        for i in 1..=25 {
            w.used = f64::from(i);
            w.limit_hit(2_000, None);
        }
        assert_eq!(w.limit_samples.len(), 20);
        assert_eq!(w.limit_samples.first().copied(), Some(6.0));
        assert_eq!(w.limit_samples.last().copied(), Some(25.0));
    }

    #[test]
    fn a_hit_with_nothing_used_teaches_nothing() {
        let mut w = window();
        w.limit_hit(2_000, Some(9_000));
        assert_eq!(w.allowance(), None);
        assert_eq!(w.resets_at_ms, Some(9_000));
    }

    #[test]
    fn a_card_may_start_until_it_would_pass_the_allowance_less_margin_and_reserve() {
        let mut w = window();
        assert!(w.may_start(1e12, 0.15, 0.3), "nothing learned yet");
        w.used = 1000.0;
        w.limit_hit(2_000, None);
        w.used = 0.0;
        // 1000 * (1 - 0.15 - 0.30) = 550
        w.used = 500.0;
        assert!(w.may_start(50.0, 0.15, 0.3));
        assert!(!w.may_start(50.1, 0.15, 0.3));
        assert!(w.may_start(300.0, 0.15, 0.0));
    }

    #[test]
    fn weighing_discounts_cached_input_and_counts_output_five_times() {
        let usage = Usage {
            input_tokens: Some(1000),
            output_tokens: Some(100),
            cache_read_tokens: Some(400),
            ..Usage::default()
        };
        // 600 + 40 + 500
        assert!((weigh(&usage, 1.0) - 1140.0).abs() < 1e-9);
        assert!((weigh(&usage, 2.0) - 2280.0).abs() < 1e-9);
        assert!(weigh(&Usage::default(), 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cached_tokens_that_outnumber_the_input_are_counted_beside_it() {
        // Recorded from a real Antigravity run: the QA pass of Phase 7.
        let usage = Usage {
            input_tokens: Some(19366),
            output_tokens: Some(595),
            cache_read_tokens: Some(30981),
            ..Usage::default()
        };
        // 19366 + 3098.1 + 2975, not 0 + 3098.1 + 2975.
        assert!((weigh(&usage, 1.0) - 25439.1).abs() < 1e-6);
    }
}
