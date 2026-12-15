//! Scan configuration and the small parsers for `--min-size` / `--older-than`.

use anyhow::{anyhow, bail, Result};
use clap::ValueEnum;
use serde::Serialize;
use std::path::PathBuf;

pub const DEFAULT_OLDER_THAN_DAYS: u32 = 30;
pub const DEFAULT_MIN_SIZE: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SortMode {
    /// Biggest space win first.
    Largest,
    /// Lowest risk first, then stalest and largest.
    Safest,
}

#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub root: PathBuf,
    /// Effective `--older-than` threshold in days (default 30).
    pub older_than_days: u32,
    /// True only if the user passed `--older-than`. The default must never leak
    /// into cache filtering (spec section 8.4), so the two are tracked apart.
    pub older_than_explicit: bool,
    pub min_size: u64,
    pub include_caches: bool,
    pub include_project_data: bool,
    pub excludes: Vec<String>,
    pub max_depth: Option<usize>,
    pub sort: SortMode,
}

impl ScanConfig {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            older_than_days: DEFAULT_OLDER_THAN_DAYS,
            older_than_explicit: false,
            min_size: DEFAULT_MIN_SIZE,
            include_caches: false,
            include_project_data: false,
            excludes: Vec::new(),
            max_depth: None,
            sort: SortMode::Safest,
        }
    }
}

/// Parses sizes such as `512`, `10MB`, `1.5GB`. Units are binary (1MB = 1024*1024).
pub fn parse_size(input: &str) -> Result<u64> {
    let s = input.trim();
    if s.is_empty() {
        bail!("empty size");
    }
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let value: f64 = num
        .parse()
        .map_err(|_| anyhow!("invalid size `{input}` (examples: 500KB, 10MB, 1GB)"))?;
    let mult: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1 << 10,
        "m" | "mb" | "mib" => 1 << 20,
        "g" | "gb" | "gib" => 1 << 30,
        "t" | "tb" | "tib" => 1 << 40,
        other => bail!("unknown size unit `{other}` in `{input}`"),
    };
    Ok((value * mult as f64) as u64)
}

/// Parses durations such as `30d`, `12w`, `6m` (30 days), `1y` (365 days).
/// A bare number means days.
pub fn parse_duration_days(input: &str) -> Result<u32> {
    let s = input.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: u32 = num
        .parse()
        .map_err(|_| anyhow!("invalid duration `{input}` (examples: 30d, 12w, 6m)"))?;
    let mult = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "d" => 1,
        "w" => 7,
        "m" => 30,
        "y" => 365,
        other => bail!("unknown duration unit `{other}` in `{input}`"),
    };
    n.checked_mul(mult)
        .ok_or_else(|| anyhow!("duration `{input}` is too large"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("512").unwrap(), 512);
        assert_eq!(parse_size("10MB").unwrap(), 10 * 1024 * 1024);
        assert_eq!(parse_size("1.5gb").unwrap(), 1_610_612_736);
        assert_eq!(parse_size(" 2 KiB ").unwrap(), 2048);
        assert!(parse_size("").is_err());
        assert!(parse_size("-5MB").is_err());
        assert!(parse_size("5XB").is_err());
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration_days("30d").unwrap(), 30);
        assert_eq!(parse_duration_days("30").unwrap(), 30);
        assert_eq!(parse_duration_days("12w").unwrap(), 84);
        assert_eq!(parse_duration_days("6m").unwrap(), 180);
        assert_eq!(parse_duration_days("1y").unwrap(), 365);
        assert!(parse_duration_days("abc").is_err());
        assert!(parse_duration_days("5h").is_err());
    }
}
