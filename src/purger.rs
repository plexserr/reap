//! Safety gates for deletion (spec section 10).
//!
//! v0.1.0 contains **only the gates**; nothing here mutates the filesystem.
//! Trash execution, the deletion log and `restore` arrive in v0.2.0 and will
//! call [`validate`] immediately before every delete (TOCTOU defense).
//!
//! Gate order: 0 mount check, path resolution (section 10.4), protected-path
//! denylist, active-environment guard.

use crate::platform::{self, MountEntry};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum GateError {
    /// Gate 0: candidate lives on a WSL2 9p/drvfs mount.
    ReportOnlyMount {
        fstype: String,
    },
    Protected {
        path: PathBuf,
        reason: &'static str,
    },
    /// The candidate is a symlink, junction or other reparse point.
    Symlinked {
        link: PathBuf,
        target: Option<PathBuf>,
    },
    ActiveEnv {
        var: &'static str,
    },
    NotFound(PathBuf),
    Io(String),
}

impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GateError::ReportOnlyMount { fstype } => write!(
                f,
                "on a {fstype} mount (WSL2 Windows drive): report-only, run the native Windows build"
            ),
            GateError::Protected { path, reason } => {
                write!(f, "{} is protected ({reason})", path.display())
            }
            GateError::Symlinked { link, target } => match target {
                Some(t) => write!(f, "{} is a link to {}; skipped", link.display(), t.display()),
                None => write!(f, "{} is a link or reparse point; skipped", link.display()),
            },
            GateError::ActiveEnv { var } => write!(f, "in use as the active environment ({var})"),
            GateError::NotFound(p) => write!(f, "{} no longer exists", p.display()),
            GateError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for GateError {}

#[derive(Debug, Clone, Default)]
pub struct GateContext {
    pub home: Option<PathBuf>,
    pub env: HashMap<String, String>,
    pub mounts: Vec<MountEntry>,
}

const ENV_KEYS: &[&str] = &[
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "NPM_CONFIG_PREFIX",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
];

impl GateContext {
    pub fn from_process() -> Self {
        let env = ENV_KEYS
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_string(), v)))
            .collect();
        Self {
            home: dirs::home_dir(),
            env,
            mounts: platform::load_mounts(),
        }
    }
}

/// Runs every gate. Call it again immediately before the delete call: the
/// result is only valid at the instant it is computed.
pub fn validate(path: &Path, ctx: &GateContext) -> Result<PathBuf, GateError> {
    check_mount(path, &ctx.mounts)?; // gate 0 on the path as given
    let resolved = resolve_for_deletion(path)?;
    check_mount(&resolved, &ctx.mounts)?; // and again after resolution
    check_protected(&resolved, ctx)?;
    check_active_env(&resolved, ctx)?;
    Ok(resolved)
}

/// Gate 0 (spec section 10).
pub fn check_mount(path: &Path, mounts: &[MountEntry]) -> Result<(), GateError> {
    match platform::fstype_for(mounts, path) {
        Some(fs) if platform::is_report_only_fstype(fs) => Err(GateError::ReportOnlyMount {
            fstype: fs.to_string(),
        }),
        _ => Ok(()),
    }
}

/// Path resolution protocol (spec section 10.4). `canonicalize()` follows
/// symlinks, so it is **never** called on the candidate itself: canonicalize
/// the parent, join the final component, then inspect that component without
/// following it.
pub fn resolve_for_deletion(path: &Path) -> Result<PathBuf, GateError> {
    let name = path.file_name().ok_or_else(|| GateError::Protected {
        path: path.to_path_buf(),
        reason: "no final path component",
    })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = fs::canonicalize(parent).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => GateError::NotFound(path.to_path_buf()),
        _ => GateError::Io(format!("{}: {e}", path.display())),
    })?;
    let joined = parent.join(name);
    let md = fs::symlink_metadata(&joined).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => GateError::NotFound(joined.clone()),
        _ => GateError::Io(format!("{}: {e}", joined.display())),
    })?;
    // Reparse-point attribute is checked directly on Windows (junctions,
    // cloud placeholders); is_symlink() alone is not relied on.
    if md.file_type().is_symlink() || platform::is_reparse_point(&md) {
        return Err(GateError::Symlinked {
            target: fs::read_link(&joined).ok(),
            link: joined,
        });
    }
    Ok(joined)
}

const UNIX_EXACT: &[&str] = &["/", "/var", "/opt", "/home", "/Users", "/Library", "/root"];
const UNIX_INSIDE: &[&str] = &[
    "/usr", "/etc", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/proc", "/sys", "/dev", "/System",
];
/// Relative to the home directory: protected exactly.
const HOME_EXACT: &[&str] = &[".config", "Documents", "Desktop"];
/// Relative to the home directory: protected including everything inside.
const HOME_INSIDE: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kaggle/kaggle.json",
    ".docker/config.json",
    ".config/gcloud",
];

/// Protected-path denylist: the second line of defense. The first is that only
/// corroborated rule matches are ever candidates.
pub fn check_protected(resolved: &Path, ctx: &GateContext) -> Result<(), GateError> {
    let path = platform::strip_verbatim(resolved);
    let deny = |reason| {
        Err(GateError::Protected {
            path: path.clone(),
            reason,
        })
    };

    if path.components().any(|c| c.as_os_str() == ".git") {
        return deny(".git directories are protected anchors");
    }
    let as_str = path.to_string_lossy();
    if looks_like_windows_path(&as_str) {
        return match protected_windows(&as_str, &ctx.env) {
            Some(reason) => deny(reason),
            None => Ok(()),
        };
    }
    if UNIX_EXACT.iter().any(|p| path == Path::new(p)) {
        return deny("system directory");
    }
    if UNIX_INSIDE.iter().any(|p| path.starts_with(p)) {
        return deny("operating-system directory");
    }
    if let Some(home) = &ctx.home {
        if home.starts_with(&path) {
            return deny("contains the user profile");
        }
        if HOME_EXACT.iter().any(|r| path == home.join(r)) {
            return deny("user data directory");
        }
        if HOME_INSIDE.iter().any(|r| path.starts_with(home.join(r))) {
            return deny("credential store");
        }
    }
    Ok(())
}

fn looks_like_windows_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Lowercase, backslash-separated, no verbatim prefix, no trailing separator.
pub fn normalize_win(s: &str) -> String {
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    let mut n = s.replace('/', "\\").to_lowercase();
    while n.len() > 3 && n.ends_with('\\') {
        n.pop();
    }
    n
}

/// Windows denylist on plain strings so it is testable on any platform.
pub fn protected_windows(path: &str, env: &HashMap<String, String>) -> Option<&'static str> {
    let norm = normalize_win(path);
    if !looks_like_windows_path(&norm) {
        return None;
    }
    let rest = norm[2..].trim_end_matches('\\');
    if rest.is_empty() {
        return Some("drive root");
    }
    for p in [
        "\\windows",
        "\\program files",
        "\\program files (x86)",
        "\\programdata",
    ] {
        if rest == p || rest.starts_with(&format!("{p}\\")) {
            return Some("operating-system or program directory");
        }
    }
    if rest == "\\users" {
        return Some("users directory");
    }
    for key in ["USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
        if let Some(v) = env.get(key) {
            if norm == normalize_win(v) {
                return Some("user profile or application data root");
            }
        }
    }
    if let Some(profile) = env.get("USERPROFILE") {
        let profile = normalize_win(profile);
        for sub in [
            "\\.ssh",
            "\\.gnupg",
            "\\.aws",
            "\\.azure",
            "\\.docker\\config.json",
        ] {
            let full = format!("{profile}{sub}");
            if norm == full || norm.starts_with(&format!("{full}\\")) {
                return Some("credential store");
            }
        }
    }
    None
}

/// Blocks deleting the environment the current process is running in (or a
/// directory that contains it). Documented limitation: environments used by
/// other terminals, kernels or containers are not detected here; a process and
/// open-handle scan is planned for v0.2.0.
pub fn check_active_env(resolved: &Path, ctx: &GateContext) -> Result<(), GateError> {
    for var in ["VIRTUAL_ENV", "CONDA_PREFIX", "NPM_CONFIG_PREFIX"] {
        let Some(value) = ctx.env.get(var).filter(|v| !v.is_empty()) else {
            continue;
        };
        let active = fs::canonicalize(value).unwrap_or_else(|_| PathBuf::from(value));
        if active.starts_with(resolved) {
            return Err(GateError::ActiveEnv { var });
        }
    }
    Ok(())
}
