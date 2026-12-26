//! What a worker reports while it runs, in one format for every CLI.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How much a worker may do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Read and plan only.
    ReadOnly,
    /// Edit files in the worktree.
    #[default]
    Edit,
    /// No permission checks. Needs `allow_full` in the configuration.
    Full,
}

/// Why a run failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The CLI isn't installed or isn't on PATH.
    CliMissing,
    /// The CLI is older than pitcrew supports.
    CliVersionUnsupported,
    /// The CLI isn't signed in.
    AuthRequired,
    /// A short-term usage limit was hit.
    RateLimited,
    /// The allowance is used up until a later date.
    QuotaExhausted,
    /// The time limit passed.
    Timeout,
    /// The job was cancelled.
    Cancelled,
    /// The CLI failed for another reason.
    CliError,
    /// pitcrew couldn't understand the CLI's output.
    ParseError,
}

impl ErrorCode {
    /// Whether another worker could succeed where this one failed.
    #[must_use]
    pub fn should_fail_over(self) -> bool {
        matches!(
            self,
            Self::CliMissing
                | Self::CliVersionUnsupported
                | Self::AuthRequired
                | Self::RateLimited
                | Self::QuotaExhausted
        )
    }
}

/// Resources a run used. A field is absent when the CLI doesn't report it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Usage {
    /// Input tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// Output tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    /// Input tokens served from a cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    /// Price at API rates. On a subscription this is not a charge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd_estimate: Option<f64>,
    /// Wall-clock time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

impl Usage {
    /// What was used after `earlier`, when both are totals of one session. The
    /// time is left out, since not every CLI counts it the same way.
    #[must_use]
    pub fn since(&self, earlier: &Self) -> Self {
        let less = |a: Option<u64>, b: Option<u64>| a.map(|a| a.saturating_sub(b.unwrap_or(0)));
        Self {
            input_tokens: less(self.input_tokens, earlier.input_tokens),
            output_tokens: less(self.output_tokens, earlier.output_tokens),
            cache_read_tokens: less(self.cache_read_tokens, earlier.cache_read_tokens),
            cost_usd_estimate: self
                .cost_usd_estimate
                .map(|a| (a - earlier.cost_usd_estimate.unwrap_or(0.0)).max(0.0)),
            duration_ms: None,
        }
    }

    /// Adds what another run of the same job used.
    pub fn add(&mut self, other: &Self) {
        let sum = |a: &mut Option<u64>, b: Option<u64>| {
            if let Some(b) = b {
                *a = Some(a.unwrap_or(0).saturating_add(b));
            }
        };
        sum(&mut self.input_tokens, other.input_tokens);
        sum(&mut self.output_tokens, other.output_tokens);
        sum(&mut self.cache_read_tokens, other.cache_read_tokens);
        sum(&mut self.duration_ms, other.duration_ms);
        if let Some(b) = other.cost_usd_estimate {
            self.cost_usd_estimate = Some(self.cost_usd_estimate.unwrap_or(0.0) + b);
        }
    }
}

/// One thing that happened during a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Event {
    /// The CLI started a session.
    Started {
        /// The CLI's own session id, used to resume.
        session_id: Option<String>,
        /// Model in use.
        model: Option<String>,
    },
    /// Text from the model.
    Message {
        /// The text.
        text: String,
    },
    /// The model asked to use a tool.
    ToolCall {
        /// Tool name.
        tool: String,
        /// Tool input.
        input: Value,
    },
    /// A file was created, edited or deleted.
    FileChange {
        /// Path relative to the worktree.
        path: String,
    },
    /// How much of the CLI's current usage window is used, from 0 to 1.
    Meter {
        /// The share used.
        used: f64,
    },
    /// Resources used so far. The last one wins.
    Usage(Usage),
    /// The CLI hit a usage limit.
    RateLimited {
        /// When the limit resets, in milliseconds since the Unix epoch, if the
        /// CLI says.
        resets_at_ms: Option<u64>,
        /// The CLI's message.
        message: String,
    },
    /// A line pitcrew didn't recognise, kept as it was.
    Raw {
        /// The original line.
        line: String,
    },
    /// The run finished successfully. Always the last event.
    Completed {
        /// The model's final answer.
        text: String,
    },
    /// The run failed. Always the last event.
    Failed {
        /// Kind of failure.
        code: ErrorCode,
        /// Human-readable detail.
        message: String,
    },
}

impl Event {
    /// Whether nothing can follow this event.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed { .. } | Self::Failed { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resumed_sessions_total_gives_only_the_new_part() {
        let total = |input, output| Usage {
            input_tokens: Some(input),
            output_tokens: Some(output),
            ..Usage::default()
        };
        assert_eq!(total(2400, 68).since(&total(1200, 34)), total(1200, 34));
        assert_eq!(total(10, 1).since(&Usage::default()), total(10, 1));
    }

    #[test]
    fn events_have_a_type_and_data_envelope() {
        let e = Event::Message { text: "hi".into() };
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(json, r#"{"type":"message","data":{"text":"hi"}}"#);
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), e);
    }
}
