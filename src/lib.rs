//! `reap`: project-aware disk cleanup for dev, data and ML machines.
//!
//! Pipeline: `cli`/`config` -> `scanner` -> `analyzer` -> `report` (and, from
//! v0.2.0, the TUI and the purger). v0.1.0 is **report-only**: nothing in this
//! crate deletes files yet. The `purger` module contains only the safety gates.

pub mod analyzer;
pub mod cli;
pub mod config;
pub mod git;
pub mod platform;
pub mod purger;
pub mod report;
pub mod rules;
pub mod scanner;
