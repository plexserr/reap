#![allow(dead_code)]
use reap::analyzer::{analyze, AnalysisOutput};
use reap::config::ScanConfig;
use reap::rules::RuleIndex;
use reap::scanner::scan;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// Writes `bytes` bytes of filler to `root/rel`, creating parent directories.
pub fn write(root: &Path, rel: &str, bytes: usize) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, vec![b'x'; bytes]).unwrap();
}

pub fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("git must be installed to run these tests")
        .success();
    assert!(ok, "git {args:?} failed");
}

pub fn git_init(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
}

pub fn set_age_days(path: &Path, days: u64, now: SystemTime) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(now - Duration::from_secs(days * 86_400))
        .unwrap();
}

/// Full pipeline with `min_size = 0` unless the closure changes it.
pub fn run(root: &Path, tweak: impl FnOnce(&mut ScanConfig)) -> AnalysisOutput {
    run_at(root, SystemTime::now(), tweak)
}

pub fn run_at(root: &Path, now: SystemTime, tweak: impl FnOnce(&mut ScanConfig)) -> AnalysisOutput {
    let mut cfg = ScanConfig::new(root.to_path_buf());
    cfg.min_size = 0;
    tweak(&mut cfg);
    let raw = scan(&cfg, &RuleIndex::builtin()).unwrap();
    analyze(&cfg, raw, now, &[])
}

/// Candidate paths relative to `root`, sorted, with `/` separators.
pub fn found(out: &AnalysisOutput, root: &Path) -> Vec<String> {
    let mut v: Vec<String> = out
        .items
        .iter()
        .map(|i| {
            i.path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    v.sort();
    v
}
