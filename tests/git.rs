//! Git-dependent behavior: gitignore corroboration, tracked-file downgrade,
//! nested .gitignore (monorepo), and activity signals.
mod common;
use common::*;
use reap::rules::Risk;
use std::fs;
use std::time::{Duration, SystemTime};

#[test]
fn js_dist_requires_git_ignored_status() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("ignored"));
    fs::write(r.join("ignored/.gitignore"), "dist/\n").unwrap();
    write(r, "ignored/package.json", 10);
    write(r, "ignored/dist/bundle.js", 100);

    git_init(&r.join("notignored"));
    write(r, "notignored/package.json", 10);
    write(r, "notignored/dist/bundle.js", 100);

    // No git repo at all: no git signal, so the rule must not match.
    write(r, "norepo/package.json", 10);
    write(r, "norepo/dist/bundle.js", 100);

    let out = run(r, |_| {});
    assert_eq!(found(&out, r), vec!["ignored/dist"]);
    assert_eq!(out.items[0].risk, Risk::Review);
    assert_eq!(out.items[0].git_state.ignored, Some(true));
}

/// A root-only gitignore parser would miss nested files, `.git/info/exclude`
/// and the global excludes file. Delegating to `git check-ignore` handles them.
#[test]
fn nested_gitignore_and_info_exclude_are_honored() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("mono"));
    write(r, "mono/packages/web/package.json", 10);
    write(r, "mono/packages/web/dist/a.js", 100);
    fs::write(r.join("mono/packages/web/.gitignore"), "dist/\n").unwrap();

    write(r, "mono/packages/api/package.json", 10);
    write(r, "mono/packages/api/build/b.js", 100);
    let exclude = r.join("mono/.git/info");
    fs::create_dir_all(&exclude).unwrap();
    fs::write(exclude.join("exclude"), "packages/api/build/\n").unwrap();

    let out = run(r, |_| {});
    assert_eq!(
        found(&out, r),
        vec!["mono/packages/api/build", "mono/packages/web/dist"]
    );
}

#[test]
fn tracked_files_downgrade_a_candidate_to_danger() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("p"));
    write(r, "p/package.json", 10);
    write(r, "p/node_modules/vendored.js", 100);
    git(&r.join("p"), &["add", "-f", "node_modules/vendored.js"]);
    let out = run(r, |_| {});
    assert_eq!(out.items.len(), 1);
    assert_eq!(out.items[0].risk, Risk::Danger);
    assert_eq!(out.items[0].git_state.tracked_files, Some(true));
}

#[test]
fn untracked_candidates_stay_safe_in_a_repo() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("p"));
    write(r, "p/package.json", 10);
    write(r, "p/node_modules/a.js", 100);
    let out = run(r, |_| {});
    assert_eq!(out.items[0].risk, Risk::Safe);
    assert_eq!(out.items[0].git_state.tracked_files, Some(false));
}

#[test]
fn activity_comes_from_source_mtimes_and_ignores_artifacts() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "p/Cargo.toml", 10);
    write(r, "p/src/main.rs", 10);
    write(r, "p/target/debug/fresh.bin", 100); // fresh but inside the artifact
    let now = SystemTime::now();
    set_age_days(&r.join("p/Cargo.toml"), 200, now);
    set_age_days(&r.join("p/src/main.rs"), 100, now);
    let out = run_at(r, now, |_| {});
    assert_eq!(out.items[0].days_inactive, Some(100));
    assert!(!out.items[0].active);
}

#[test]
fn git_signals_override_stale_file_mtimes() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("p"));
    write(r, "p/Cargo.toml", 10);
    write(r, "p/target/a", 100);
    let now = SystemTime::now();
    set_age_days(&r.join("p/Cargo.toml"), 400, now);
    // .git/HEAD was just created, so the project counts as recently active.
    let out = run_at(r, now + Duration::from_secs(60), |_| {});
    assert_eq!(out.items[0].days_inactive, Some(0));
    assert!(out.items[0].active);
}

#[test]
fn missing_manifest_is_a_review_warning_not_a_score_boost() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "scripts/.venv/pyvenv.cfg", 10);
    write(r, "scripts/run.py", 10);
    let out = run(r, |_| {});
    let item = &out.items[0];
    assert!(!item.has_manifest);
    assert_eq!(item.risk, Risk::Review);
    assert!(item.warnings.iter().any(|w| w.contains("manifest")));
}
