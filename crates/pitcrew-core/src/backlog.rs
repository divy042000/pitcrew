//! When background work may start: only when nobody is using the CLI, only near
//! the end of its usage window, and only with allowance to spare.

use crate::config::Backlog;

/// What is true right now about one CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    /// Milliseconds since the hub last called a pitcrew tool.
    pub quiet_ms: u64,
    /// Milliseconds until the CLI's usage window resets, if known.
    pub resets_in_ms: Option<u64>,
    /// Whether the window has room for the card after keeping the backlog reserve.
    pub has_room: bool,
    /// Tokens background work has used on this CLI in the last day.
    pub tokens_today: u64,
    /// Background changes waiting for the founder.
    pub unreviewed: usize,
}

/// `Ok` if a background card may start on `cli`, else the first reason it may not.
pub fn backlog_may_start(backlog: &Backlog, cli: &str, facts: &Facts) -> Result<(), &'static str> {
    if !backlog.enabled {
        return Err("background work is off");
    }
    if facts.quiet_ms < backlog.quiet_minutes.saturating_mul(60_000) {
        return Err("the hub was used recently");
    }
    match facts.resets_in_ms {
        Some(left) if left <= backlog.reset_within_minutes.saturating_mul(60_000) => {}
        Some(_) => return Err("the usage window doesn't reset soon"),
        None => return Err("the usage window's end isn't known"),
    }
    if !facts.has_room {
        return Err("not enough allowance is left after the reserve");
    }
    // No budget named for a CLI means none to spend.
    let daily = backlog.daily_tokens.get(cli).copied().unwrap_or(0);
    if facts.tokens_today >= daily {
        return Err("today's background budget for this CLI is used");
    }
    if facts.unreviewed >= backlog.max_unreviewed {
        return Err("too many background changes are waiting for review");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backlog() -> Backlog {
        Backlog {
            enabled: true,
            daily_tokens: [("codex".to_string(), 100_000)].into(),
            ..Backlog::default()
        }
    }

    fn fine() -> Facts {
        Facts {
            quiet_ms: 30 * 60_000,
            resets_in_ms: Some(10 * 60_000),
            has_room: true,
            tokens_today: 0,
            unreviewed: 0,
        }
    }

    #[test]
    fn all_conditions_met_lets_it_start() {
        assert_eq!(backlog_may_start(&backlog(), "codex", &fine()), Ok(()));
    }

    #[test]
    fn each_condition_blocks_on_its_own() {
        let off = Backlog {
            enabled: false,
            ..backlog()
        };
        let cases: Vec<(Backlog, &str, Facts, &str)> = vec![
            (off, "codex", fine(), "background work is off"),
            (
                backlog(),
                "codex",
                Facts {
                    quiet_ms: 19 * 60_000,
                    ..fine()
                },
                "the hub was used recently",
            ),
            (
                backlog(),
                "codex",
                Facts {
                    resets_in_ms: Some(61 * 60_000),
                    ..fine()
                },
                "the usage window doesn't reset soon",
            ),
            (
                backlog(),
                "codex",
                Facts {
                    resets_in_ms: None,
                    ..fine()
                },
                "the usage window's end isn't known",
            ),
            (
                backlog(),
                "codex",
                Facts {
                    has_room: false,
                    ..fine()
                },
                "not enough allowance is left after the reserve",
            ),
            (
                backlog(),
                "codex",
                Facts {
                    tokens_today: 100_000,
                    ..fine()
                },
                "today's background budget for this CLI is used",
            ),
            (
                backlog(),
                "agy",
                fine(),
                "today's background budget for this CLI is used",
            ),
            (
                backlog(),
                "codex",
                Facts {
                    unreviewed: 10,
                    ..fine()
                },
                "too many background changes are waiting for review",
            ),
        ];
        for (config, cli, facts, why) in cases {
            assert_eq!(backlog_may_start(&config, cli, &facts), Err(why), "{why}");
        }
    }
}
