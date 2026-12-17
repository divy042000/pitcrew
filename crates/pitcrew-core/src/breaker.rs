//! Circuit breakers: an area of work that keeps failing stops itself.

/// How long failures count towards tripping the breaker.
pub const WINDOW_MS: u64 = 24 * 60 * 60 * 1000;
/// Failures within the window that trip it.
pub const LIMIT: usize = 3;

/// Whether the failures, as times in milliseconds, trip the breaker at `now`:
/// at least [`LIMIT`] of them within the last 24 hours.
#[must_use]
pub fn tripped(events: &[u64], now: u64) -> bool {
    events
        .iter()
        .filter(|t| **t <= now && now - **t <= WINDOW_MS)
        .count()
        >= LIMIT
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;

    #[test]
    fn three_failures_within_a_day_trip_it() {
        let now = 100 * HOUR;
        assert!(!tripped(&[], now));
        assert!(!tripped(&[now - HOUR, now - 2 * HOUR], now));
        assert!(tripped(&[now - HOUR, now - 2 * HOUR, now], now));
    }

    #[test]
    fn old_failures_do_not_count() {
        let now = 100 * HOUR;
        let old = [now - 25 * HOUR, now - 30 * HOUR, now - HOUR];
        assert!(!tripped(&old, now));
        // Exactly 24 hours ago still counts.
        assert!(tripped(&[now - 24 * HOUR, now - HOUR, now], now));
    }
}
