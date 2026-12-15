//! Text and JSON reports.

use crate::analyzer::{AnalysisOutput, ReclaimableItem};
use crate::config::ScanConfig;
use anyhow::Result;
use serde::Serialize;
use std::io::Write;

pub fn human_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

fn risk_label(item: &ReclaimableItem) -> &'static str {
    match item.risk {
        crate::rules::Risk::Safe => "safe",
        crate::rules::Risk::Review => "review",
        crate::rules::Risk::Danger => "danger",
    }
}

fn category_label(item: &ReclaimableItem) -> String {
    serde_json::to_value(item.category)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn render_text(cfg: &ScanConfig, out: &AnalysisOutput, w: &mut impl Write) -> Result<()> {
    writeln!(
        w,
        "reap {} | scanned {} | report-only (v0.1.0 never deletes)",
        env!("CARGO_PKG_VERSION"),
        cfg.root.display()
    )?;
    let stale: Vec<&ReclaimableItem> = out.items.iter().filter(|i| !i.active).collect();
    let active_hidden = out.items.len() - stale.len();

    if stale.is_empty() {
        writeln!(w, "\nNo reclaimable items found.")?;
    } else {
        writeln!(
            w,
            "\n{:<7} {:>10} {:>6}  {:<14} PATH",
            "RISK", "SIZE", "AGE", "CATEGORY"
        )?;
        for item in &stale {
            let age = item
                .days_inactive
                .map_or_else(|| "-".to_string(), |d| format!("{d}d"));
            writeln!(
                w,
                "{:<7} {:>10} {:>6}  {:<14} {}",
                risk_label(item),
                human_bytes(item.size_bytes),
                age,
                category_label(item),
                item.path.display()
            )?;
            let mut notes = vec![format!("regen: {}", item.regen_hint)];
            notes.extend(item.warnings.iter().cloned());
            writeln!(w, "{:<7} {}", "", notes.join(" | "))?;
        }
        let total: u64 = stale.iter().map(|i| i.size_bytes).sum();
        writeln!(w, "\n{} items, {} total", stale.len(), human_bytes(total))?;
    }

    let mut footer = Vec::new();
    if active_hidden > 0 {
        footer.push(format!(
            "{active_hidden} active (touched within {}d) hidden",
            cfg.older_than_days
        ));
    }
    if out.hidden_project_data > 0 {
        footer.push(format!(
            "{} project-data dir(s) hidden (use --include-project-data)",
            out.hidden_project_data
        ));
    }
    if out.skipped_dirs > 0 {
        footer.push(format!(
            "{} dir(s) skipped (permissions or errors)",
            out.skipped_dirs
        ));
    }
    if !footer.is_empty() {
        writeln!(w, "{}", footer.join("; "))?;
    }
    Ok(())
}

#[derive(Serialize)]
struct Totals {
    stale_items: usize,
    stale_bytes: u64,
    active_items: usize,
}

#[derive(Serialize)]
struct JsonReport<'a> {
    tool: &'static str,
    version: &'static str,
    root: String,
    older_than_days: u32,
    min_size_bytes: u64,
    items: &'a [ReclaimableItem],
    totals: Totals,
    hidden_project_data: usize,
    skipped_dirs: u64,
}

pub fn render_json(cfg: &ScanConfig, out: &AnalysisOutput, w: &mut impl Write) -> Result<()> {
    let stale = out.items.iter().filter(|i| !i.active);
    let report = JsonReport {
        tool: "reap",
        version: env!("CARGO_PKG_VERSION"),
        root: cfg.root.to_string_lossy().into_owned(),
        older_than_days: cfg.older_than_days,
        min_size_bytes: cfg.min_size,
        items: &out.items,
        totals: Totals {
            stale_items: stale.clone().count(),
            stale_bytes: stale.map(|i| i.size_bytes).sum(),
            active_items: out.items.iter().filter(|i| i.active).count(),
        },
        hidden_project_data: out.hidden_project_data,
        skipped_dirs: out.skipped_dirs,
    };
    serde_json::to_writer_pretty(&mut *w, &report)?;
    writeln!(w)?;
    Ok(())
}
