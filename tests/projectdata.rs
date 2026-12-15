//! `mlruns` (ProjectData) is exempt from --older-than and hidden by default.
mod common;
use common::*;
use reap::rules::{Category, Risk};
use std::time::SystemTime;

fn fixture(r: &std::path::Path) {
    write(r, "ml/requirements.txt", 10);
    write(r, "ml/mlruns/0/meta.yaml", 100);
}

#[test]
fn hidden_by_default_with_a_footer_count() {
    let t = tempfile::tempdir().unwrap();
    fixture(t.path());
    let out = run(t.path(), |_| {});
    assert!(out.items.is_empty());
    assert_eq!(out.hidden_project_data, 1);
}

#[test]
fn listed_with_flag_regardless_of_age_never_active_and_danger() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    fixture(r);
    let now = SystemTime::now();
    // Fresh project: a regenerable item here would be "active" (hidden)...
    let out = run_at(r, now, |c| c.include_project_data = true);
    assert_eq!(out.items.len(), 1);
    let item = &out.items[0];
    assert_eq!(item.category, Category::ProjectData);
    assert_eq!(item.risk, Risk::Danger);
    // ...but ProjectData is never filtered by age.
    assert!(!item.active);
    assert_eq!(out.hidden_project_data, 0);
}
