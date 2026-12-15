//! Mount-type detection with a mocked /proc/mounts (WSL2 gate 0 inputs).
use reap::platform::{fstype_for, is_report_only, parse_mounts};
use std::path::Path;

const WSL: &str = "\
/dev/sdc / ext4 rw,relatime 0 0
C:\\134 /mnt/c 9p rw,noatime,aname=drvfs;path=C:\\;uid=1000 0 0
D:\\134 /mnt/d 9p rw,noatime,aname=drvfs 0 0
";

#[test]
fn drives_are_report_only_and_ext4_is_not() {
    let m = parse_mounts(WSL);
    assert!(is_report_only(&m, Path::new("/mnt/c/Users/me/proj/.venv")));
    assert!(is_report_only(&m, Path::new("/mnt/d/data")));
    assert!(!is_report_only(&m, Path::new("/home/me/proj/.venv")));
    assert_eq!(fstype_for(&m, Path::new("/home/me")), Some("ext4"));
}

#[test]
fn empty_mount_table_never_blocks() {
    assert!(!is_report_only(&[], Path::new("/mnt/c/x")));
}
