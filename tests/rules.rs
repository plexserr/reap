//! False-positive fixtures: source directories that merely share a basename
//! with a build artifact must never be candidates.
mod common;
use common::*;
use reap::rules::{Category, Risk};

#[test]
fn source_dirs_named_like_artifacts_are_not_candidates() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "proj/build/main.c", 100); // no CMake/Gradle/package.json
    write(r, "proj/dist/readme.txt", 100);
    write(r, "proj/target/notes.md", 100); // no Cargo.toml / pom.xml
    write(r, "proj/env/config.yml", 100); // no pyvenv.cfg
    write(r, "proj/venv/app.py", 100);
    write(r, "proj/Library/book.txt", 100); // no ProjectSettings
    write(r, "proj/node_modules/x.js", 100); // no package.json
    assert!(found(&run(r, |_| {}), r).is_empty());
}

#[test]
fn corroborated_rules_match() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "rs/Cargo.toml", 10);
    write(r, "rs/target/debug/a.bin", 1000);
    write(r, "py/requirements.txt", 10);
    write(r, "py/.venv/pyvenv.cfg", 10);
    write(r, "py/.venv/lib/x.py", 500);
    write(r, "py/pkg/__pycache__/m.cpython-311.pyc", 50);
    write(r, "js/package.json", 10);
    write(r, "js/node_modules/a/index.js", 2000);
    write(r, "js/next.config.js", 10);
    write(r, "js/.next/cache/b", 300);
    let out = run(r, |_| {});
    assert_eq!(
        found(&out, r),
        vec![
            "js/.next",
            "js/node_modules",
            "py/.venv",
            "py/pkg/__pycache__",
            "rs/target"
        ]
    );
    let target = out.items.iter().find(|i| i.rule == "rust-target").unwrap();
    assert_eq!(target.size_bytes, 1000);
    assert_eq!(target.file_count, 1);
    assert_eq!(target.category, Category::RustTarget);
}

#[test]
fn shared_basename_with_two_passing_rules_is_ambiguous_and_review() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("proj"));
    write(r, "proj/.gitignore", 0);
    std::fs::write(r.join("proj/.gitignore"), "build/\n").unwrap();
    write(r, "proj/package.json", 10);
    write(r, "proj/CMakeLists.txt", 10);
    write(r, "proj/build/out.o", 100);
    let out = run(r, |_| {});
    let item = &out.items[0];
    assert_eq!(item.matched_rules.len(), 2, "{:?}", item.matched_rules);
    assert_eq!(item.risk, Risk::Review);
    assert!(item.warnings.iter().any(|w| w.contains("ambiguous")));
}

#[test]
fn target_with_pom_xml_uses_the_maven_rule() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "j/pom.xml", 10);
    write(r, "j/target/classes/A.class", 100);
    let out = run(r, |_| {});
    assert_eq!(out.items.len(), 1);
    assert_eq!(out.items[0].rule, "maven-target");
}
