//! Git is queried, never parsed (spec sections 6.2 and 7.1).
//!
//! `git` itself resolves nested `.gitignore` files, `.git/info/exclude` and the
//! global `core.excludesFile`; a root-only gitignore parser would miss all
//! three. Queries are batched: one process per repository, not per candidate.
//! Every query returns `None` on failure so callers treat the signal as unknown.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn git_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        Command::new("git")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

/// Nearest ancestor (or `start` itself) containing a `.git` entry. `.git` may be
/// a file (worktrees, submodules), so only existence is checked.
pub fn find_repo_root(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(p) = cur {
        if std::fs::symlink_metadata(p.join(".git")).is_ok() {
            return Some(p.to_path_buf());
        }
        cur = p.parent();
    }
    None
}

#[cfg(unix)]
fn path_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}
#[cfg(not(unix))]
fn path_bytes(p: &Path) -> Vec<u8> {
    p.to_string_lossy().replace('\\', "/").into_bytes()
}
#[cfg(unix)]
fn bytes_path(b: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(b))
}
#[cfg(not(unix))]
fn bytes_path(b: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(b).into_owned())
}

fn nul_joined(rels: &[PathBuf]) -> Vec<u8> {
    let mut input = Vec::new();
    for r in rels {
        input.extend(path_bytes(r));
        input.push(0);
    }
    input
}

fn split_nul(out: &[u8]) -> Vec<PathBuf> {
    out.split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(bytes_path)
        .collect()
}

/// Runs `git -C repo <args>` feeding `input` on stdin. Returns stdout when the
/// exit code is in `ok_codes`.
fn run_with_stdin(repo: &Path, args: &[&str], input: Vec<u8>, ok_codes: &[i32]) -> Option<Vec<u8>> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    // Write on a thread so a large input cannot deadlock against stdout.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    let code = out.status.code()?;
    ok_codes.contains(&code).then_some(out.stdout)
}

fn run(repo: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// Which of `rels` (paths relative to `repo`) are git-ignored. Exit code 1
/// ("nothing ignored") is a valid answer; anything else is a failure (`None`).
pub fn check_ignored(repo: &Path, rels: &[PathBuf]) -> Option<HashSet<PathBuf>> {
    if rels.is_empty() {
        return Some(HashSet::new());
    }
    let out = run_with_stdin(
        repo,
        &["check-ignore", "--stdin", "-z"],
        nul_joined(rels),
        &[0, 1],
    )?;
    Some(split_nul(&out).into_iter().collect())
}

/// Which of `rels` contain at least one git-tracked file.
///
/// `git ls-files` has no `--pathspec-from-file`, so pathspecs go on the command
/// line. They are sent in chunks bounded by total bytes to stay well under
/// ARG_MAX (Linux) and the 32 KB command-line limit (Windows); a repo with many
/// candidates therefore costs a few processes, not one per candidate.
pub fn tracked_under(repo: &Path, rels: &[PathBuf]) -> Option<HashSet<PathBuf>> {
    const CHUNK_BYTES: usize = 12_000;
    let mut tracked_files: Vec<PathBuf> = Vec::new();
    let mut start = 0;
    while start < rels.len() {
        let mut end = start;
        let mut bytes = 0;
        while end < rels.len()
            && (end == start || bytes + rels[end].as_os_str().len() < CHUNK_BYTES)
        {
            bytes += rels[end].as_os_str().len() + 1;
            end += 1;
        }
        let out = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["--literal-pathspecs", "ls-files", "-z", "--"])
            .args(&rels[start..end])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        tracked_files.extend(split_nul(&out.stdout));
        start = end;
    }
    Some(
        rels.iter()
            .filter(|r| tracked_files.iter().any(|t| t.starts_with(r)))
            .cloned()
            .collect(),
    )
}

pub fn last_commit_time(repo: &Path) -> Option<SystemTime> {
    let out = run(repo, &["log", "-1", "--format=%ct"])?;
    let secs: u64 = String::from_utf8_lossy(&out).trim().parse().ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(secs))
}

/// True if tracked files have uncommitted changes (untracked files are ignored
/// so this stays cheap on large trees).
pub fn is_dirty(repo: &Path) -> Option<bool> {
    let out = run(
        repo,
        &["status", "--porcelain", "-z", "--untracked-files=no"],
    )?;
    Some(!out.is_empty())
}
