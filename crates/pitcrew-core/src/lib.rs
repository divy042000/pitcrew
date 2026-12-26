//! Core types for pitcrew: task cards, jobs, events and configuration.
//!
//! This crate does no I/O.

pub mod backlog;
pub mod breaker;
pub mod calibrate;
pub mod card;
pub mod config;
pub mod event;
pub mod experiment;
pub mod job;
pub mod ledger;
pub mod org;
pub mod quota;
pub mod review;
pub mod risk;
pub mod trust;
pub mod verify;

pub use card::{Acceptance, CardError, CardKind, Contract, Difficulty, Risk, Target, TaskCard};
pub use config::{
    Autonomy, Charter, Config, ConfigError, LoadedConfig, RoutePick, RunnerConfig, Verify,
};
pub use event::{ErrorCode, Event, Permission, Usage};
pub use job::{Job, JobStatus, Purpose, TransitionError};
pub use ledger::LedgerEntry;
pub use review::Review;
pub use verify::CommandError;
