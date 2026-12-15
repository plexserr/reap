use reap::analyzer::{age_factor, score, sort_items, GitState, ReclaimableItem};
use reap::config::SortMode;
use reap::rules::{Category, Risk};
use std::path::PathBuf;

const MB: u64 = 1024 * 1024;

fn item(name: &str, size_mb: u64, days: u32, risk: Risk) -> ReclaimableItem {
    ReclaimableItem {
        path: PathBuf::from(name),
        category: Category::PythonEnv,
        rule: "python-venv",
        rule_name: "x",
        risk,
        size_bytes: size_mb * MB,
        file_count: 1,
        days_inactive: Some(days),
        active: false,
        has_manifest: true,
        git_state: GitState {
            repo: None,
            ignored: None,
            tracked_files: None,
            dirty: None,
            unknown: false,
        },
        matched_rules: vec![],
        regen_hint: "",
        mutable: true,
        priority_score: score(size_mb * MB, Some(days)),
        warnings: vec![],
    }
}

#[test]
fn age_term_saturates_at_one_year() {
    assert_eq!(age_factor(Some(365)), age_factor(Some(5000)));
    assert!(age_factor(Some(0)) < age_factor(Some(365)));
}

#[test]
fn old_tiny_env_does_not_outrank_a_large_recent_one() {
    // The v0.1.0-spec formula let a 5 MB env idle for 3 years beat 20 GB idle 60 days.
    assert!(score(20 * 1024 * MB, Some(60)) > score(5 * MB, Some(1095)));
}

#[test]
fn sort_modes_are_distinct() {
    let mut items = vec![
        item("big-review", 9000, 400, Risk::Review),
        item("small-safe", 50, 400, Risk::Safe),
        item("big-safe", 3000, 10, Risk::Safe),
    ];
    sort_items(&mut items, SortMode::Largest);
    assert_eq!(items[0].path, PathBuf::from("big-review"));
    sort_items(&mut items, SortMode::Safest);
    let order: Vec<_> = items.iter().map(|i| i.path.to_str().unwrap()).collect();
    // Safe items first, highest score first: a 50 MB env idle for 400 days
    // (score ~8.6) outranks a 3 GB env idle for 10 days (~3.9). Review is last
    // even though it is the biggest item.
    assert_eq!(order, vec!["small-safe", "big-safe", "big-review"]);
}
