//! Analyzer (spec sections 6.2 and 8): resolves git-dependent corroboration in
//! batched per-repository queries, computes activity and risk, filters, scores
//! and sorts.

use crate::config::{ScanConfig, SortMode};
use crate::git;
use crate::platform::{self, MountEntry};
use crate::rules::{Category, Risk};
use crate::scanner::{RawCandidate, ScanOutput};
use serde::{Serialize, Serializer};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

fn ser_path<S: Serializer>(p: &Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&p.to_string_lossy())
}

fn ser_opt_path<S: Serializer>(p: &Option<PathBuf>, s: S) -> Result<S::Ok, S::Error> {
    match p {
        Some(p) => s.serialize_some(&*p.to_string_lossy()),
        None => s.serialize_none(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GitState {
    #[serde(serialize_with = "ser_opt_path")]
    pub repo: Option<PathBuf>,
    pub ignored: Option<bool>,
    pub tracked_files: Option<bool>,
    pub dirty: Option<bool>,
    /// True when git was needed but unavailable or a query failed.
    pub unknown: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReclaimableItem {
    #[serde(serialize_with = "ser_path")]
    pub path: PathBuf,
    pub category: Category,
    pub rule: &'static str,
    pub rule_name: &'static str,
    pub risk: Risk,
    pub size_bytes: u64,
    pub file_count: u64,
    pub days_inactive: Option<u32>,
    /// Newer than `--older-than`: shown in JSON, hidden in the text report.
    pub active: bool,
    pub has_manifest: bool,
    pub git_state: GitState,
    pub matched_rules: Vec<&'static str>,
    pub regen_hint: &'static str,
    /// False on report-only mounts (WSL2 9p/drvfs).
    pub mutable: bool,
    pub priority_score: f64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Default)]
pub struct AnalysisOutput {
    pub items: Vec<ReclaimableItem>,
    /// `ProjectData` directories hidden because `--include-project-data` is off.
    pub hidden_project_data: usize,
    pub skipped_dirs: u64,
}

// ---------------------------------------------------------------- scoring

/// Age term saturates at 365 days so an old tiny env cannot outrank a large one.
pub fn age_factor(days_inactive: Option<u32>) -> f64 {
    1.0 + f64::from(days_inactive.unwrap_or(0).min(365)) / 90.0
}

pub fn score(size_bytes: u64, days_inactive: Option<u32>) -> f64 {
    let mb = size_bytes as f64 / (1024.0 * 1024.0);
    (mb + 1.0).log10() * age_factor(days_inactive)
}

pub fn sort_items(items: &mut [ReclaimableItem], mode: SortMode) {
    match mode {
        SortMode::Largest => items.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| a.path.cmp(&b.path))
        }),
        SortMode::Safest => items.sort_by(|a, b| {
            a.risk
                .cmp(&b.risk)
                .then_with(|| b.priority_score.total_cmp(&a.priority_score))
                .then_with(|| b.size_bytes.cmp(&a.size_bytes))
                .then_with(|| a.path.cmp(&b.path))
        }),
    }
}

// --------------------------------------------------------------- activity

const MANIFESTS: &[&str] = &[
    "pyproject.toml",
    "requirements.txt",
    "setup.py",
    "package.json",
    "Cargo.toml",
    "CMakeLists.txt",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "go.mod",
    ".git",
];

fn has_manifest(project: &Path) -> bool {
    MANIFESTS
        .iter()
        .any(|m| fs::symlink_metadata(project.join(m)).is_ok())
}

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "build",
    "dist",
    ".venv",
    "venv",
    "env",
    ".conda",
    "__pycache__",
    ".next",
    ".nuxt",
    ".gradle",
    "mlruns",
    "Library",
    "CMakeFiles",
    ".idea",
    ".vscode",
    ".mypy_cache",
    ".pytest_cache",
    ".tox",
];

/// Newest mtime of non-artifact files in `project`, up to depth 2 (bounded work).
fn newest_source_mtime(project: &Path) -> Option<SystemTime> {
    let mut newest: Option<SystemTime> = None;
    let mut budget = 20_000usize;
    let mut stack = vec![(project.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            if budget == 0 {
                return newest;
            }
            budget -= 1;
            let Ok(md) = entry.metadata() else { continue };
            let ft = md.file_type();
            if ft.is_file() {
                if let Ok(m) = md.modified() {
                    newest = Some(newest.map_or(m, |n| n.max(m)));
                }
            } else if ft.is_dir() && depth < 2 {
                let name = entry.file_name();
                if !SKIP_DIRS.iter().any(|s| name == *s) {
                    stack.push((entry.path(), depth + 1));
                }
            }
        }
    }
    newest
}

fn git_dir_mtime(repo: &Path) -> Option<SystemTime> {
    let dot_git = repo.join(".git");
    let mut newest: Option<SystemTime> = None;
    for f in ["HEAD", "index", "FETCH_HEAD"] {
        if let Ok(m) = fs::metadata(dot_git.join(f)).and_then(|m| m.modified()) {
            newest = Some(newest.map_or(m, |n| n.max(m)));
        }
    }
    newest
}

fn days_between(now: SystemTime, then: SystemTime) -> u32 {
    now.duration_since(then)
        .map(|d: Duration| (d.as_secs() / 86_400) as u32)
        .unwrap_or(0)
}

// --------------------------------------------------------------- analysis

#[derive(Default)]
struct RepoInfo {
    ignored: Option<HashSet<PathBuf>>,
    tracked: Option<HashSet<PathBuf>>,
    dirty: Option<bool>,
    last_commit: Option<SystemTime>,
}

struct Pending {
    cand: RawCandidate,
    repo: Option<PathBuf>,
}

pub fn analyze(
    cfg: &ScanConfig,
    raw: ScanOutput,
    now: SystemTime,
    mounts: &[MountEntry],
) -> AnalysisOutput {
    let git_ok = git::git_available();

    let pending: Vec<Pending> = raw
        .candidates
        .into_iter()
        .map(|cand| {
            let repo = cand.path.parent().and_then(git::find_repo_root);
            Pending { cand, repo }
        })
        .collect();

    // One batched query set per repository, not per candidate.
    let mut by_repo: BTreeMap<&Path, Vec<&Pending>> = BTreeMap::new();
    for p in &pending {
        if let Some(r) = &p.repo {
            by_repo.entry(r.as_path()).or_default().push(p);
        }
    }
    let mut repo_info: HashMap<PathBuf, RepoInfo> = HashMap::new();
    for (repo, group) in &by_repo {
        let mut info = RepoInfo::default();
        if git_ok {
            let all: Vec<PathBuf> = group
                .iter()
                .filter_map(|p| rel(repo, &p.cand.path))
                .collect();
            let needs: Vec<PathBuf> = group
                .iter()
                .filter(|p| p.cand.matches.iter().any(|m| m.needs_git))
                .filter_map(|p| rel(repo, &p.cand.path))
                .collect();
            info.ignored = git::check_ignored(repo, &needs);
            info.tracked = git::tracked_under(repo, &all);
            info.dirty = git::is_dirty(repo);
            info.last_commit = git::last_commit_time(repo);
        }
        repo_info.insert(repo.to_path_buf(), info);
    }

    let mut project_mtime: HashMap<PathBuf, Option<SystemTime>> = HashMap::new();
    let mut out = AnalysisOutput {
        skipped_dirs: raw.skipped_dirs,
        ..Default::default()
    };

    for p in pending {
        let Pending { cand, repo } = p;
        let parent = cand.path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let rel_path = repo.as_ref().and_then(|r| rel(r, &cand.path));
        let info = repo.as_ref().and_then(|r| repo_info.get(r));

        let needs_git_any = cand.matches.iter().any(|m| m.needs_git);
        let ignored = match (info, &rel_path) {
            (Some(i), Some(r)) => i.ignored.as_ref().map(|s| s.contains(r)),
            _ => None,
        };
        let tracked = match (info, &rel_path) {
            (Some(i), Some(r)) => i.tracked.as_ref().map(|s| s.contains(r)),
            _ => None,
        };
        // Git was needed but we could not get an answer (not a failure for
        // candidates outside any repo, which simply have no git signal).
        let unknown = repo.is_some() && (tracked.is_none() || (needs_git_any && ignored.is_none()));

        // Drop rules whose git-ignored requirement is not satisfied. Outside a
        // repo, or when git is unknown, they do not match.
        let remaining: Vec<_> = cand
            .matches
            .iter()
            .filter(|m| !m.needs_git || ignored == Some(true))
            .collect();
        let Some(primary) = remaining.first() else {
            continue;
        };
        let rule = primary.rule;

        if cand.size_bytes < cfg.min_size {
            continue;
        }
        if rule.category == Category::ProjectData && !cfg.include_project_data {
            out.hidden_project_data += 1;
            continue;
        }

        let manifest = has_manifest(&parent);
        let mut warnings = Vec::new();
        let mut risk = rule.risk;
        if remaining.len() > 1 {
            risk = risk.max(Risk::Review);
            let ids: Vec<&str> = remaining.iter().map(|m| m.rule.id).collect();
            warnings.push(format!("ambiguous match ({})", ids.join(", ")));
        }
        if tracked == Some(true) {
            risk = Risk::Danger;
            warnings.push("contains git-tracked files".to_string());
        }
        if unknown {
            risk = risk.max(Risk::Review);
            warnings.push("git status unknown".to_string());
        }
        if !manifest && rule.category.is_regenerable_project_item() {
            risk = risk.max(Risk::Review);
            warnings.push("no recognized project manifest".to_string());
        }
        if info.and_then(|i| i.dirty) == Some(true) {
            warnings.push("repository has uncommitted changes".to_string());
        }

        let mutable = !platform::is_report_only(mounts, &cand.path);
        if !mutable {
            warnings.push("report-only mount (9p/drvfs)".to_string());
        }

        // Activity: newest of source mtimes and git signals (spec 8.1).
        let source = *project_mtime
            .entry(parent.clone())
            .or_insert_with(|| newest_source_mtime(&parent));
        let mut newest = source;
        if let Some(r) = &repo {
            for t in [git_dir_mtime(r), info.and_then(|i| i.last_commit)]
                .into_iter()
                .flatten()
            {
                newest = Some(newest.map_or(t, |n| n.max(t)));
            }
        }
        let days = newest.map(|t| days_between(now, t));
        let active = rule.category.is_regenerable_project_item()
            && days.is_some_and(|d| d <= cfg.older_than_days);

        out.items.push(ReclaimableItem {
            path: cand.path,
            category: rule.category,
            rule: rule.id,
            rule_name: rule.name,
            risk,
            size_bytes: cand.size_bytes,
            file_count: cand.file_count,
            days_inactive: days,
            active,
            has_manifest: manifest,
            git_state: GitState {
                repo,
                ignored: needs_git_any.then_some(ignored).flatten(),
                tracked_files: tracked,
                dirty: info.and_then(|i| i.dirty),
                unknown,
            },
            matched_rules: remaining.iter().map(|m| m.rule.id).collect(),
            regen_hint: rule.regen_hint,
            mutable,
            priority_score: score(cand.size_bytes, days),
            warnings,
        });
    }

    sort_items(&mut out.items, cfg.sort);
    out
}

fn rel(repo: &Path, path: &Path) -> Option<PathBuf> {
    path.strip_prefix(repo).ok().map(Path::to_path_buf)
}
