use anyhow::{bail, Context, Result};
use clap::Parser;
use reap::analyzer::analyze;
use reap::cli::{Cli, Command, ScanArgs};
use reap::platform;
use reap::report::{render_json, render_text};
use reap::rules::RuleIndex;
use reap::scanner::scan;
use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::time::SystemTime;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("reap: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Restore(_)) => {
            bail!("`reap restore` arrives in v0.2.0 together with Trash support")
        }
        None => scan_command(cli.scan),
    }
}

fn scan_command(args: ScanArgs) -> Result<()> {
    if args.permanent || args.yes {
        bail!("deletion is not implemented in v0.1.0 (report-only); it arrives in v0.2.0");
    }
    if args.dedup {
        bail!("--dedup arrives in v0.4.0");
    }
    if args.caches {
        eprintln!("reap: note: --caches arrives in v0.3.0; ignoring");
    }
    if args.config.is_some() {
        eprintln!("reap: note: --config arrives in v1.0.0; ignoring");
    }
    let mut cfg = args.to_config()?;
    let root = std::fs::canonicalize(&cfg.root)
        .with_context(|| format!("cannot access {}", cfg.root.display()))?;
    if !root.is_dir() {
        bail!("{} is not a directory", root.display());
    }
    cfg.root = platform::strip_verbatim(&root);

    let mounts = platform::load_mounts();
    if platform::is_report_only(&mounts, &cfg.root) {
        eprintln!(
            "reap: warning: {} is on a 9p/drvfs mount (WSL2 Windows drive). Scanning is slow \
             and mutation is disabled here; run the native Windows build for this drive.",
            cfg.root.display()
        );
        // 9P lock contention: cap the worker pool at 4 threads.
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build_global();
    }

    let index = RuleIndex::builtin();
    let raw = scan(&cfg, &index)?;
    let analysis = analyze(&cfg, raw, SystemTime::now(), &mounts);

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if args.json {
        render_json(&cfg, &analysis, &mut out)?;
    } else {
        render_text(&cfg, &analysis, &mut out)?;
        if !io::stdout().is_terminal() {
            // Non-interactive: nothing to confirm in v0.1.0, state the mode once.
            eprintln!("reap: non-interactive run; report mode");
        }
    }
    Ok(())
}
