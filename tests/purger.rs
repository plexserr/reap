//! Safety gates: denylist, path resolution, TOCTOU re-validation, active-env
//! guard and the WSL mount gate.
use reap::platform::{parse_mounts, MountEntry};
use reap::purger::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
#[allow(dead_code)]
fn ctx(home: &str) -> GateContext {
    GateContext {
        home: Some(PathBuf::from(home)),
        ..Default::default()
    }
}
#[cfg(unix)]
#[test]
fn denylist_blocks_roots_os_dirs_home_and_credentials() {
    let c = ctx("/home/me");
    for p in [
        "/",
        "/usr/lib/python3/dist-packages",
        "/etc",
        "/var",
        "/opt",
        "/home",
        "/home/me",
        "/home/me/.config",
        "/home/me/Documents",
        "/home/me/.ssh",
        "/home/me/.ssh/keys",
        "/home/me/.aws",
        "/home/me/.config/gcloud/creds",
        "/home/me/.kaggle/kaggle.json",
        "/home/me/proj/.git",
        "/home/me/proj/.git/objects",
    ] {
        assert!(
            matches!(
                check_protected(Path::new(p), &c),
                Err(GateError::Protected { .. })
            ),
            "{p} should be protected"
        );
    }
    // An ancestor of the profile is protected too.
    assert!(check_protected(Path::new("/home"), &c).is_err());
}

#[cfg(unix)]
#[test]
fn ordinary_project_paths_pass_the_denylist() {
    let c = ctx("/home/me");
    for p in [
        "/home/me/proj/.venv",
        "/home/me/projects/app/node_modules",
        "/opt/proj/target",
        "/tmp/x/build",
        "/home/me/.cache/pip",           // caches are legitimate targets
        "/home/me/.kaggle/competitions", // only kaggle.json is protected
    ] {
        assert!(check_protected(Path::new(p), &c).is_ok(), "{p} should pass");
    }
}

#[test]
fn windows_denylist_on_plain_strings() {
    let mut env = HashMap::new();
    env.insert("USERPROFILE".to_string(), r"C:\Users\Me".to_string());
    env.insert(
        "APPDATA".to_string(),
        r"C:\Users\Me\AppData\Roaming".to_string(),
    );
    env.insert(
        "LOCALAPPDATA".to_string(),
        r"C:\Users\Me\AppData\Local".to_string(),
    );
    for p in [
        r"C:\",
        r"c:/",
        r"C:\Windows",
        r"C:\Windows\System32",
        r"C:\Program Files",
        r"C:\Program Files (x86)\App",
        r"C:\ProgramData",
        r"C:\Users",
        r"C:\Users\Me",
        r"\\?\C:\Users\Me",
        r"C:\Users\Me\AppData\Roaming",
        r"C:\Users\Me\AppData\Local",
        r"C:\Users\Me\.ssh",
        r"C:\Users\Me\.aws\config",
        r"D:\Windows",
    ] {
        assert!(
            protected_windows(p, &env).is_some(),
            "{p} should be protected"
        );
    }
    for p in [
        r"C:\Users\Me\proj\.venv",
        r"C:\Users\Me\AppData\Local\pip\Cache",
        r"D:\work\app\node_modules",
    ] {
        assert!(protected_windows(p, &env).is_none(), "{p} should pass");
    }
}

#[cfg(unix)]
#[test]
fn symlinked_candidates_are_rejected_and_never_resolved_through() {
    use std::os::unix::fs::symlink;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir_all(r.join("tmp-env")).unwrap();
    std::fs::create_dir_all(r.join("proj")).unwrap();
    symlink(r.join("tmp-env"), r.join("proj/venv")).unwrap();
    let err = validate(&r.join("proj/venv"), &GateContext::default()).unwrap_err();
    match err {
        GateError::Symlinked { link, target } => {
            assert!(link.ends_with("proj/venv"));
            assert_eq!(target, Some(r.join("tmp-env")));
        }
        other => panic!("expected Symlinked, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_parent_reached_through_a_symlink_is_resolved_then_checked() {
    use std::os::unix::fs::symlink;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    std::fs::create_dir_all(r.join("real/.venv")).unwrap();
    symlink(r.join("real"), r.join("alias")).unwrap();
    // Candidate is a real dir; only its *parent* path goes through a link.
    let resolved = validate(&r.join("alias/.venv"), &GateContext::default()).unwrap();
    assert_eq!(
        resolved,
        std::fs::canonicalize(r.join("real")).unwrap().join(".venv")
    );
}

/// TOCTOU: a path valid at selection time must be rejected if it is swapped for
/// a symlink before the delete call re-validates it.
#[cfg(unix)]
#[test]
fn revalidation_catches_a_swap_to_a_symlink() {
    use std::os::unix::fs::symlink;
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    let cand = r.join("proj/.venv");
    std::fs::create_dir_all(&cand).unwrap();
    std::fs::create_dir_all(r.join("precious")).unwrap();
    let c = GateContext::default();
    assert!(validate(&cand, &c).is_ok());
    std::fs::remove_dir(&cand).unwrap();
    symlink(r.join("precious"), &cand).unwrap();
    assert!(matches!(
        validate(&cand, &c),
        Err(GateError::Symlinked { .. })
    ));
}

#[test]
fn missing_paths_report_not_found() {
    let t = tempfile::tempdir().unwrap();
    let err = validate(&t.path().join("gone/.venv"), &GateContext::default()).unwrap_err();
    assert!(matches!(err, GateError::NotFound(_)));
}

#[test]
fn active_env_guard_blocks_the_env_and_its_ancestors() {
    let t = tempfile::tempdir().unwrap();
    let r = std::fs::canonicalize(t.path()).unwrap();
    std::fs::create_dir_all(r.join("proj/.venv/bin")).unwrap();
    let mut c = GateContext::default();
    c.env.insert(
        "VIRTUAL_ENV".into(),
        r.join("proj/.venv").to_string_lossy().into_owned(),
    );
    assert_eq!(
        validate(&r.join("proj/.venv"), &c),
        Err(GateError::ActiveEnv { var: "VIRTUAL_ENV" })
    );
    // Deleting a directory that contains the active env is blocked as well.
    assert!(matches!(
        check_active_env(&r.join("proj"), &c),
        Err(GateError::ActiveEnv { .. })
    ));
    // An unrelated env is fine.
    std::fs::create_dir_all(r.join("other/.venv")).unwrap();
    assert!(validate(&r.join("other/.venv"), &c).is_ok());
    // CONDA_PREFIX and NPM_CONFIG_PREFIX are covered too.
    let mut c2 = GateContext::default();
    c2.env.insert(
        "CONDA_PREFIX".into(),
        r.join("other/.venv").to_string_lossy().into_owned(),
    );
    assert_eq!(
        validate(&r.join("other/.venv"), &c2),
        Err(GateError::ActiveEnv {
            var: "CONDA_PREFIX"
        })
    );
}

#[test]
fn gate_zero_refuses_9p_and_drvfs_mounts() {
    let mounts: Vec<MountEntry> =
        parse_mounts("C:\\134 /mnt/c 9p rw,aname=drvfs 0 0\n/dev/sdc / ext4 rw 0 0\n");
    assert_eq!(
        check_mount(Path::new("/mnt/c/proj/.venv"), &mounts),
        Err(GateError::ReportOnlyMount {
            fstype: "9p".into()
        })
    );
    assert!(check_mount(Path::new("/home/me/proj/.venv"), &mounts).is_ok());
    // validate() applies the gate before touching the filesystem at all.
    let c = GateContext {
        mounts,
        ..Default::default()
    };
    assert!(matches!(
        validate(Path::new("/mnt/c/does/not/exist/.venv"), &c),
        Err(GateError::ReportOnlyMount { .. })
    ));
}
