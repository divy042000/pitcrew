//! Runs AI coding CLIs as pitcrew workers.
//!
//! A [`Runner`] starts one CLI for one task and reports what happens as
//! [`Event`](pitcrew_core::Event)s. pitcrew never reads a CLI's login or
//! credential files; each CLI signs itself in.

mod agy;
mod external;
mod fake;
pub mod probe;
pub mod process;
mod runner;

pub use agy::AgyRunner;
pub use external::{ExternalRunner, PROTOCOL, parse_line, request_line};
pub use fake::FakeRunner;
pub use runner::{Canceller, Outcome, Probe, RunError, RunHandle, RunRequest, Runner, SignedIn};
