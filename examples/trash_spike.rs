//! v0.2.0 spike: what does the `trash` crate actually do on this machine?
//!
//! Throwaway experiment, not part of the shipped binary. It answers the open
//! questions in the design brief (sections 10.1 and 10.2) so the deletion log
//! and `reap restore` are built on observed behavior instead of assumptions.
//!
//!   cargo run --example trash_spike
//!   cargo run --example trash_spike -- --dir D:\scratch          # another drive
//!   cargo run --example trash_spike -- --big-mb 4096             # quota overflow probe
//!
//! Everything it creates lives in a scratch directory and is cleaned up. It
//! only ever touches paths it created itself.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

// ---- bin access: only Windows and non-macOS Unix have `trash::os_limited` ----

#[cfg(any(
    target_os = "windows",
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )
))]
mod bin {
    pub const SUPPORTED: bool = true;
    pub type Item = trash::TrashItem;
    pub fn list() -> Result<Vec<Item>, String> {
        trash::os_limited::list().map_err(|e| format!("{e:?}"))
    }
    pub fn restore(items: Vec<Item>) -> Result<(), String> {
        trash::os_limited::restore_all(items).map_err(|e| format!("{e:?}"))
    }
    pub fn purge(items: Vec<Item>) -> Result<(), String> {
        trash::os_limited::purge_all(items).map_err(|e| format!("{e:?}"))
    }
    pub fn original(item: &Item) -> std::path::PathBuf {
        item.original_path()
    }
    pub fn deleted_at(item: &Item) -> i64 {
        item.time_deleted
    }
}

#[cfg(not(any(
    target_os = "windows",
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )
)))]
mod bin {
    pub const SUPPORTED: bool = false;
    /// Placeholder so the shared code type-checks where `os_limited` is missing.
    #[allow(dead_code)]
    pub struct Item;
    pub fn list() -> Result<Vec<Item>, String> {
        Err("trash::os_limited is not available on this platform".into())
    }
    pub fn restore(_: Vec<Item>) -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn purge(_: Vec<Item>) -> Result<(), String> {
        Err("unsupported".into())
    }
    pub fn original(_: &Item) -> std::path::PathBuf {
        Default::default()
    }
    pub fn deleted_at(_: &Item) -> i64 {
        0
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn make_dir(dir: &Path, files: usize, bytes_each: usize) {
    fs::create_dir_all(dir).unwrap();
    for i in 0..files {
        fs::write(dir.join(format!("f{i}.bin")), vec![b'x'; bytes_each]).unwrap();
    }
}

fn matches(items: &[bin::Item], path: &Path, since: i64) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter(|(_, it)| bin::original(it) == path && bin::deleted_at(it) >= since - 2)
        .map(|(i, _)| i)
        .collect()
}

fn section(title: &str) {
    println!("\n== {title}");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let base = arg("--dir")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let big_mb: usize = arg("--big-mb").and_then(|v| v.parse().ok()).unwrap_or(0);
    let scratch = base.join(format!("reap-trash-spike-{}", std::process::id()));
    fs::create_dir_all(&scratch).expect("cannot create scratch dir");

    println!("reap trash spike");
    println!(
        "os            : {} / {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("scratch dir   : {}", scratch.display());
    println!(
        "os_limited    : {}",
        if bin::SUPPORTED {
            "available"
        } else {
            "NOT available (list/restore untested)"
        }
    );

    let mut leftovers: Vec<bin::Item> = Vec::new();

    // ---- 1. basic delete + verification ------------------------------------
    section("1. basic delete, then find it in the bin");
    let one = scratch.join("one");
    make_dir(&one, 3, 1024);
    let t0 = now_secs();
    let r = trash::delete(&one);
    println!("trash::delete -> {r:?}");
    println!("original removed from disk: {}", !one.exists());
    if bin::SUPPORTED {
        match bin::list() {
            Ok(items) => {
                let m = matches(&items, &one, t0);
                println!("bin entries total       : {}", items.len());
                println!("matched by path + time  : {}  (expect 1)", m.len());
                if let Some(&i) = m.first() {
                    println!(
                        "time_deleted (secs)     : {}  (batch start was {t0})",
                        bin::deleted_at(&items[i])
                    );
                }
                let mut items = items;
                let mut mine = Vec::new();
                for i in m.into_iter().rev() {
                    mine.push(items.swap_remove(i));
                }
                leftovers.extend(mine);
            }
            Err(e) => println!("list failed: {e}"),
        }
    }

    // ---- 2. batch: one list() call vs one per item -------------------------
    section("2. batch of 50 deletes: cost of one list() vs per-item list()");
    let batch_start = now_secs();
    let dirs: Vec<PathBuf> = (0..50)
        .map(|i| scratch.join(format!("batch-{i}")))
        .collect();
    for d in &dirs {
        make_dir(d, 2, 512);
    }
    let t = Instant::now();
    let failures = dirs.iter().filter(|d| trash::delete(d).is_err()).count();
    println!("50 deletes took {:?}, failures: {failures}", t.elapsed());
    if bin::SUPPORTED {
        let t = Instant::now();
        match bin::list() {
            Ok(items) => {
                println!(
                    "ONE list() call: {:?} for a bin of {} entries",
                    t.elapsed(),
                    items.len()
                );
                let found = dirs
                    .iter()
                    .filter(|d| !matches(&items, d, batch_start).is_empty())
                    .count();
                println!("batch items matched in a single pass: {found}/50  (expect 50)");
                let t = Instant::now();
                for _ in 0..5 {
                    let _ = bin::list();
                }
                println!(
                    "5 more list() calls: {:?}  (x10 would be the per-item cost for 50 items)",
                    t.elapsed()
                );
                let mut items = items;
                let mut idx: Vec<usize> = dirs
                    .iter()
                    .flat_map(|d| matches(&items, d, batch_start))
                    .collect();
                idx.sort_unstable();
                for i in idx.into_iter().rev() {
                    leftovers.push(items.swap_remove(i));
                }
            }
            Err(e) => println!("list failed: {e}"),
        }
    }

    // ---- 3. restore and restore collision ----------------------------------
    section("3. restore, and restore when the original path is occupied");
    if bin::SUPPORTED {
        let victim = scratch.join("restore-me");
        make_dir(&victim, 1, 100);
        let t0 = now_secs();
        let _ = trash::delete(&victim);
        let items = bin::list().unwrap_or_default();
        let mut items = items;
        let m = matches(&items, &victim, t0);
        if let Some(&i) = m.first() {
            let item = items.swap_remove(i);
            let r = bin::restore(vec![item]);
            println!("restore_all -> {r:?}");
            println!("original path exists again: {}", victim.exists());
        } else {
            println!("could not find the item to restore");
        }

        // Collision: trash it again, recreate the same path, then restore.
        let t1 = now_secs();
        let _ = trash::delete(&victim);
        make_dir(&victim, 1, 100); // path is occupied again
        let mut items = bin::list().unwrap_or_default();
        let m = matches(&items, &victim, t1);
        if let Some(&i) = m.first() {
            let item = items.swap_remove(i);
            let r = bin::restore(vec![item]);
            println!("restore onto occupied path -> {r:?}  (we expect a collision error, not an overwrite)");
        }
        // The collision left the second trashed copy in the bin: queue it for cleanup.
        let _ = fs::remove_dir_all(&victim);
        if let Ok(mut items) = bin::list() {
            let mut idx = matches(&items, &victim, t1);
            idx.sort_unstable();
            for i in idx.into_iter().rev() {
                leftovers.push(items.swap_remove(i));
            }
        }
    } else {
        println!("skipped: needs trash::os_limited");
    }

    // ---- 4. quota overflow probe -------------------------------------------
    section("4. Recycle Bin quota overflow probe");
    if big_mb == 0 {
        println!("skipped. Re-run with --big-mb <N> where N exceeds your bin quota.");
        println!("On Windows: right-click Recycle Bin > Properties shows the max size per drive.");
        println!("Use --dir <path on that drive> so the item goes to that drive's bin.");
    } else {
        let big = scratch.join("big");
        fs::create_dir_all(&big).unwrap();
        let chunk = vec![b'x'; 1024 * 1024];
        for i in 0..big_mb {
            if i % 256 == 0 {
                fs::write(big.join(format!("part{}.bin", i / 256)), b"").unwrap();
            }
            use std::io::Write;
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(big.join(format!("part{}.bin", i / 256)))
                .unwrap();
            f.write_all(&chunk).unwrap();
        }
        println!("created {big_mb} MiB test directory");
        let t0 = now_secs();
        let t = Instant::now();
        let r = trash::delete(&big);
        println!("trash::delete -> {r:?} in {:?}", t.elapsed());
        println!("original removed from disk: {}", !big.exists());
        if bin::SUPPORTED {
            match bin::list() {
                Ok(mut items) => {
                    let m = matches(&items, &big, t0);
                    println!("found in bin: {}", !m.is_empty());
                    if m.is_empty() && r.is_ok() && !big.exists() {
                        println!(">>> CONFIRMED: delete returned Ok, the folder is gone, and it is NOT in the");
                        println!(">>> bin. reap must classify this as `permanent_overflow`, never as `trash`.");
                    }
                    for i in m.into_iter().rev() {
                        leftovers.push(items.swap_remove(i));
                    }
                }
                Err(e) => println!("list failed: {e}"),
            }
        }
    }

    // ---- cleanup -------------------------------------------------------------
    section("cleanup");
    if bin::SUPPORTED && !leftovers.is_empty() {
        let n = leftovers.len();
        println!(
            "purging {n} test item(s) from the bin: {:?}",
            bin::purge(leftovers)
        );
    }
    let _ = fs::remove_dir_all(&scratch);
    println!("scratch dir removed: {}", !scratch.exists());
}
