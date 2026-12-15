//! Platform capability layer (spec section 7.3): mount-type detection, file
//! identity for hardlink collapse, and reparse-point detection.
//!
//! Known v0.1.0 limitation: on Windows `hardlink_id` returns `None` (no
//! hardlink collapse yet). std's `file_index()` is unstable; the planned fix is
//! `GetFileInformationByHandle` via `windows-sys` or the `same-file` crate.

use std::fs::Metadata;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub mount_point: PathBuf,
    pub fstype: String,
}

/// Parses the contents of `/proc/mounts`.
pub fn parse_mounts(contents: &str) -> Vec<MountEntry> {
    contents
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let _device = parts.next()?;
            let mount_point = parts.next()?;
            let fstype = parts.next()?;
            Some(MountEntry {
                mount_point: PathBuf::from(unescape_mount(mount_point)),
                fstype: fstype.to_string(),
            })
        })
        .collect()
}

/// `/proc/mounts` escapes space, tab, newline and backslash as `\NNN` octal.
fn unescape_mount(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 4 <= bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let v = (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            out.push(v);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads the live mount table. Empty on platforms without `/proc/mounts`.
pub fn load_mounts() -> Vec<MountEntry> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/mounts")
            .map(|c| parse_mounts(&c))
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// Filesystem type of the longest mount point that contains `path`.
pub fn fstype_for<'a>(mounts: &'a [MountEntry], path: &Path) -> Option<&'a str> {
    mounts
        .iter()
        .filter(|m| path.starts_with(&m.mount_point))
        .max_by_key(|m| m.mount_point.components().count())
        .map(|m| m.fstype.as_str())
}

/// WSL2 exposes Windows drives as `9p` (aname=drvfs) mounts. Detection is by
/// filesystem type, not by path, because `wsl.conf` can move the automount root.
pub fn is_report_only_fstype(fstype: &str) -> bool {
    fstype == "9p" || fstype == "drvfs" || fstype == "fuse.drvfs"
}

pub fn is_report_only(mounts: &[MountEntry], path: &Path) -> bool {
    fstype_for(mounts, path).is_some_and(is_report_only_fstype)
}

/// Identity of a multiply-linked file, `(device, inode)`. `None` for files with
/// a single link (no collapse needed) and on platforms without support.
#[cfg(unix)]
pub fn hardlink_id(md: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    if md.nlink() > 1 {
        Some((md.dev(), md.ino()))
    } else {
        None
    }
}

#[cfg(not(unix))]
pub fn hardlink_id(_md: &Metadata) -> Option<(u64, u64)> {
    None
}

/// True for NTFS reparse points (junctions, symlinks, cloud placeholders).
/// Always false off Windows. Deliberately checks the attribute directly rather
/// than relying on `file_type().is_symlink()` alone (spec section 10.4).
#[cfg(windows)]
pub fn is_reparse_point(md: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub fn is_reparse_point(_md: &Metadata) -> bool {
    false
}

/// Strips the Windows verbatim prefix (`\\?\` and `\\?\UNC\`) for display and
/// comparison. A no-op for ordinary paths.
pub fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest.to_string())
    } else {
        p.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
sysfs /sys sysfs rw,nosuid 0 0
/dev/sdc / ext4 rw,relatime 0 0
C:\\134 /mnt/c 9p rw,noatime,aname=drvfs 0 0
tmpfs /mnt/wsl tmpfs rw 0 0
/dev/sdd /mnt/my\\040disk ext4 rw 0 0
";

    #[test]
    fn parses_and_unescapes() {
        let m = parse_mounts(SAMPLE);
        assert_eq!(m.len(), 5);
        assert_eq!(m[2].mount_point, PathBuf::from("/mnt/c"));
        assert_eq!(m[2].fstype, "9p");
        assert_eq!(m[4].mount_point, PathBuf::from("/mnt/my disk"));
    }

    #[test]
    fn longest_prefix_wins() {
        let m = parse_mounts(SAMPLE);
        assert_eq!(fstype_for(&m, Path::new("/home/u/proj")), Some("ext4"));
        assert_eq!(fstype_for(&m, Path::new("/mnt/c/Users/u")), Some("9p"));
        assert_eq!(fstype_for(&m, Path::new("/mnt/wsl/x")), Some("tmpfs"));
    }

    #[test]
    fn report_only_is_by_fstype_not_path() {
        let m = parse_mounts(SAMPLE);
        assert!(is_report_only(&m, Path::new("/mnt/c/proj/.venv")));
        assert!(!is_report_only(&m, Path::new("/home/u/proj/.venv")));
        // Automount root moved: same 9p mount at a custom location.
        let moved = parse_mounts("C:\\134 /windrives/c 9p rw,aname=drvfs 0 0\n");
        assert!(is_report_only(&moved, Path::new("/windrives/c/proj")));
        assert!(!is_report_only(&moved, Path::new("/mnt/c/proj")));
    }

    #[test]
    fn verbatim_prefix_is_stripped() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\Users\u")),
            PathBuf::from(r"C:\Users\u")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\srv\share")
        );
        assert_eq!(
            strip_verbatim(Path::new("/home/u")),
            PathBuf::from("/home/u")
        );
    }
}
