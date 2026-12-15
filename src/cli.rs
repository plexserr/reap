//! Command-line interface (spec section 4).
//!
//! `restore` is the only subcommand. With `args_conflicts_with_subcommands`,
//! scan flags cannot be mixed with it, and a directory literally named `restore`
//! is scanned as `./restore`.

use crate::config::{parse_duration_days, parse_size, ScanConfig, SortMode};
use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "reap",
    version,
    about = "Project-aware disk cleanup for dev, data and ML machines",
    args_conflicts_with_subcommands = true,
    disable_version_flag = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub scan: ScanArgs,

    /// Print version information
    #[arg(short = 'v', long = "version", action = clap::ArgAction::Version)]
    version: Option<bool>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Restore items moved to the OS Trash by a previous run (arrives in v0.2.0)
    Restore(RestoreArgs),
}

#[derive(Args, Debug)]
pub struct RestoreArgs {
    /// Log entry to restore
    pub log_entry: Option<String>,
    /// Restore the most recent run
    #[arg(long)]
    pub last: bool,
}

#[derive(Args, Debug, Default)]
pub struct ScanArgs {
    /// Root directory to scan (default: current directory)
    pub path: Option<PathBuf>,

    /// Regenerable project items only: flag projects inactive longer than DUR (default 30d)
    #[arg(long, value_name = "DUR")]
    pub older_than: Option<String>,

    /// Minimum item size to report, e.g. 10MB or 1GB (default 5MB)
    #[arg(short = 'm', long, value_name = "SIZE")]
    pub min_size: Option<String>,

    /// Include global tool and ML caches (arrives in v0.3.0)
    #[arg(long)]
    pub caches: bool,

    /// Duplicate large-file detection (arrives in v0.4.0)
    #[arg(long)]
    pub dedup: bool,

    /// List ProjectData items such as mlruns (hidden by default, never pre-selected)
    #[arg(long)]
    pub include_project_data: bool,

    /// Ignore paths matching this glob (repeatable)
    #[arg(long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Limit traversal depth
    #[arg(long, value_name = "N")]
    pub max_depth: Option<usize>,

    /// Sort order
    #[arg(long, value_enum, value_name = "MODE")]
    pub sort: Option<SortMode>,

    /// Report only; never mutate (v0.1.0 is always report-only)
    #[arg(long)]
    pub dry_run: bool,

    /// Move selected items to the OS Trash (default mutation mode; arrives in v0.2.0)
    #[arg(long)]
    pub trash: bool,

    /// Permanently delete (arrives in v0.2.0)
    #[arg(long)]
    pub permanent: bool,

    /// Required for any mutation in non-interactive mode (arrives in v0.2.0)
    #[arg(long)]
    pub yes: bool,

    /// Machine-readable JSON output
    #[arg(long)]
    pub json: bool,

    /// TOML rule config (arrives in v1.0.0)
    #[arg(short = 'c', long, value_name = "FILE")]
    pub config: Option<PathBuf>,
}

impl ScanArgs {
    pub fn to_config(&self) -> Result<ScanConfig> {
        let mut cfg = ScanConfig::new(self.path.clone().unwrap_or_else(|| PathBuf::from(".")));
        if let Some(o) = &self.older_than {
            cfg.older_than_days = parse_duration_days(o)?;
            cfg.older_than_explicit = true;
        }
        if let Some(m) = &self.min_size {
            cfg.min_size = parse_size(m)?;
        }
        cfg.include_caches = self.caches;
        cfg.include_project_data = self.include_project_data;
        cfg.excludes = self.exclude.clone();
        cfg.max_depth = self.max_depth;
        if let Some(s) = self.sort {
            cfg.sort = s;
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_path_scan() {
        let cli = Cli::try_parse_from(["reap", "./proj", "--json"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(
            cli.scan.path.as_deref(),
            Some(std::path::Path::new("./proj"))
        );
        assert!(cli.scan.json);
    }

    #[test]
    fn restore_is_a_subcommand() {
        let cli = Cli::try_parse_from(["reap", "restore", "--last"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Restore(RestoreArgs { last: true, .. }))
        ));
    }

    #[test]
    fn directory_named_restore_needs_dot_slash() {
        let cli = Cli::try_parse_from(["reap", "./restore"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(
            cli.scan.path.as_deref(),
            Some(std::path::Path::new("./restore"))
        );
    }

    #[test]
    fn report_is_no_longer_a_subcommand() {
        let cli = Cli::try_parse_from(["reap", "report"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(
            cli.scan.path.as_deref(),
            Some(std::path::Path::new("report"))
        );
    }

    #[test]
    fn restore_rejects_scan_flags() {
        assert!(Cli::try_parse_from(["reap", "restore", "--json"]).is_err());
    }

    /// Observed clap behavior: `restore` is a subcommand only as the first
    /// argument. After a scan flag it is an ordinary path, so `reap --json
    /// restore` scans a directory named `restore` instead of erroring.
    #[test]
    fn restore_after_a_scan_flag_is_a_path() {
        let cli = Cli::try_parse_from(["reap", "--json", "restore"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(
            cli.scan.path.as_deref(),
            Some(std::path::Path::new("restore"))
        );
    }

    #[test]
    fn older_than_default_is_not_explicit() {
        let cli = Cli::try_parse_from(["reap"]).unwrap();
        let cfg = cli.scan.to_config().unwrap();
        assert_eq!(cfg.older_than_days, 30);
        assert!(!cfg.older_than_explicit);
        let cli = Cli::try_parse_from(["reap", "--older-than", "30d"]).unwrap();
        assert!(cli.scan.to_config().unwrap().older_than_explicit);
    }
}
