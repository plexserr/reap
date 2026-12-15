//! Parallel filesystem scanner (spec section 7).
//!
//! A custom `rayon` walker is used on purpose: the `ignore` crate's default
//! filters would skip hidden directories (`.venv`, `.next`) and everything in
//! `.gitignore` (`node_modules`, `target`), which are exactly the targets. This
//! walker applies **no** ignore filtering; gitignore status is a separate
//! corroboration signal resolved later through git itself.
//!
//! Pruning saves rule evaluation, not I/O: sizing a confirmed candidate still
//! walks its subtree, but in a tight loop with no rule or string matching.

use crate::config::ScanConfig;
use crate::platform;
use crate::rules::{RuleIndex, RuleMatch};
use anyhow::Result;
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug)]
pub struct RawCandidate {
    pub path: PathBuf,
    pub matches: Vec<RuleMatch>,
    pub size_bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Default)]
pub struct ScanOutput {
    pub candidates: Vec<RawCandidate>,
    pub skipped_dirs: u64,
}

struct Shared<'a> {
    index: &'a RuleIndex,
    root: &'a Path,
    excludes: GlobSet,
    max_depth: Option<usize>,
    skipped: AtomicU64,
    seen_links: Mutex<HashSet<(u64, u64)>>,
    found: Mutex<Vec<RawCandidate>>,
}

impl Shared<'_> {
    fn is_excluded(&self, path: &Path) -> bool {
        if self.excludes.is_empty() {
            return false;
        }
        self.excludes.is_match(path)
            || path
                .strip_prefix(self.root)
                .is_ok_and(|rel| self.excludes.is_match(rel))
    }

    /// True the first time a multiply-linked file is seen, so shared hardlinks
    /// are never double-counted.
    fn first_sighting(&self, id: (u64, u64)) -> bool {
        self.seen_links.lock().unwrap().insert(id)
    }
}

pub fn scan(cfg: &ScanConfig, index: &RuleIndex) -> Result<ScanOutput> {
    let mut builder = GlobSetBuilder::new();
    for pattern in &cfg.excludes {
        builder.add(Glob::new(pattern)?);
    }
    let shared = Shared {
        index,
        root: &cfg.root,
        excludes: builder.build()?,
        max_depth: cfg.max_depth,
        skipped: AtomicU64::new(0),
        seen_links: Mutex::new(HashSet::new()),
        found: Mutex::new(Vec::new()),
    };
    rayon::scope(|s| walk(s, cfg.root.clone(), 0, &shared));

    let mut candidates = shared.found.into_inner().unwrap();
    candidates.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(ScanOutput {
        candidates,
        skipped_dirs: shared.skipped.load(Ordering::Relaxed),
    })
}

fn walk<'s, 'a: 's>(scope: &rayon::Scope<'s>, dir: PathBuf, depth: usize, sh: &'s Shared<'a>) {
    let entries = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(_) => {
            sh.skipped.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };
    let child_depth = depth + 1;
    if sh.max_depth.is_some_and(|m| child_depth > m) {
        return;
    }
    for entry in entries {
        let Ok(entry) = entry else {
            sh.skipped.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        // DirEntry::file_type does not follow symlinks: symlinked directories
        // report is_symlink() and are skipped here, never traversed.
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        // Junctions and cloud placeholders: check the reparse attribute too.
        if let Ok(md) = entry.metadata() {
            if platform::is_reparse_point(&md) {
                continue;
            }
        }
        let name = entry.file_name();
        if name == ".git" {
            continue; // protected anchor: pruned for speed, never a candidate
        }
        let path = entry.path();
        if sh.is_excluded(&path) {
            continue;
        }
        if let Some(name) = name.to_str() {
            let matches = sh.index.match_dir(&path, name);
            if !matches.is_empty() {
                // Confirmed candidate: prune (no rule evaluation below it) and
                // size it in its own task.
                scope.spawn(move |_| {
                    let (size_bytes, file_count) = dir_size(&path, sh);
                    sh.found.lock().unwrap().push(RawCandidate {
                        path,
                        matches,
                        size_bytes,
                        file_count,
                    });
                });
                continue;
            }
        }
        scope.spawn(move |s| walk(s, path, child_depth, sh));
    }
}

/// Tight size-summation loop: no rule matching, symlinks and reparse points are
/// not followed, hardlinked files are counted once.
fn dir_size(root: &Path, sh: &Shared<'_>) -> (u64, u64) {
    let mut size = 0u64;
    let mut files = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            sh.skipped.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        for entry in rd.flatten() {
            let Ok(md) = entry.metadata() else { continue };
            let ft = md.file_type();
            if ft.is_dir() {
                if !platform::is_reparse_point(&md) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() {
                if let Some(id) = platform::hardlink_id(&md) {
                    if !sh.first_sighting(id) {
                        continue;
                    }
                }
                size += md.len();
                files += 1;
            }
        }
    }
    (size, files)
}
