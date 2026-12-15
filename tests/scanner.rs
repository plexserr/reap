mod common;
use common::*;

/// Regression: the walker must apply NO ignore filtering. The `ignore` crate's
/// defaults would hide both `.venv` (hidden) and `node_modules` (.gitignore).
#[test]
fn hidden_and_gitignored_targets_are_found() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    git_init(&r.join("proj"));
    std::fs::write(r.join("proj/.gitignore"), "node_modules\n.venv\n").unwrap();
    write(r, "proj/package.json", 10);
    write(r, "proj/node_modules/a.js", 100);
    write(r, "proj/.venv/pyvenv.cfg", 10);
    let out = run(r, |_| {});
    assert_eq!(found(&out, r), vec!["proj/.venv", "proj/node_modules"]);
}

#[test]
fn nested_matches_collapse_into_the_outermost() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "p/package.json", 10);
    write(r, "p/node_modules/a/package.json", 10);
    write(r, "p/node_modules/a/node_modules/b/x.js", 400);
    write(r, "p/node_modules/top.js", 100);
    let out = run(r, |_| {});
    assert_eq!(found(&out, r), vec!["p/node_modules"]);
    assert_eq!(out.items[0].size_bytes, 10 + 400 + 100);
    assert_eq!(out.items[0].file_count, 3);
}

#[cfg(unix)]
#[test]
fn symlinked_directories_are_never_followed() {
    use std::os::unix::fs::symlink;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "real/Cargo.toml", 10);
    write(r, "real/target/big.bin", 5000);
    write(r, "other/note.txt", 1);
    // A link to a directory full of artifacts, and a symlinked candidate name.
    symlink(r.join("real"), r.join("other/link-to-real")).unwrap();
    write(r, "ext/shared/pyvenv.cfg", 10);
    write(r, "other/py/requirements.txt", 10);
    symlink(r.join("ext/shared"), r.join("other/py/.venv")).unwrap();
    let out = run(r, |_| {});
    // Only the real target; the link and the symlinked .venv are not traversed.
    assert_eq!(found(&out, r), vec!["real/target"]);
    // A symlink loop must not hang or recurse.
    symlink(r, r.join("other/loop")).unwrap();
    assert_eq!(found(&run(r, |_| {}), r), vec!["real/target"]);
}

#[cfg(unix)]
#[test]
fn hardlinked_files_are_counted_once() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "p/package.json", 10);
    write(r, "p/node_modules/a/file.bin", 1000);
    std::fs::hard_link(
        r.join("p/node_modules/a/file.bin"),
        r.join("p/node_modules/b.bin"),
    )
    .unwrap();
    let out = run(r, |_| {});
    assert_eq!(out.items[0].size_bytes, 1000);
    assert_eq!(out.items[0].file_count, 1);
}

#[test]
fn max_depth_and_exclude_and_min_size() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "a/package.json", 10);
    write(r, "a/node_modules/x", 3000);
    write(r, "deep/er/est/package.json", 10);
    write(r, "deep/er/est/node_modules/x", 3000);
    write(r, "skipme/package.json", 10);
    write(r, "skipme/node_modules/x", 3000);

    let all = found(&run(r, |_| {}), r);
    assert_eq!(all.len(), 3);

    let shallow = found(&run(r, |c| c.max_depth = Some(2)), r);
    assert_eq!(shallow, vec!["a/node_modules", "skipme/node_modules"]);

    let excl = found(&run(r, |c| c.excludes = vec!["**/skipme/**".into()]), r);
    assert_eq!(excl, vec!["a/node_modules", "deep/er/est/node_modules"]);

    assert!(run(r, |c| c.min_size = 10_000).items.is_empty());
}

#[test]
fn unreadable_directories_are_counted_not_fatal() {
    // Skipped on platforms/users where chmod 000 does not block reads (root).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        write(r, "ok/package.json", 10);
        write(r, "ok/node_modules/x", 100);
        write(r, "locked/inner/x", 1);
        let locked = r.join("locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let blocked = std::fs::read_dir(&locked).is_err();
        let out = run(r, |_| {});
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(found(&out, r), vec!["ok/node_modules"]);
        if blocked {
            assert_eq!(out.skipped_dirs, 1);
        }
    }
}
