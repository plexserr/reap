# reap

Project-aware disk cleanup for dev, data and ML machines.

`du` and `ncdu` show bytes. `reap` shows **what a folder is**, whether it can be
regenerated, how stale its project is, and how risky it is to remove.

> **Status: v0.1.0, report-only.** This release scans and reports. It never
> deletes anything. Trash support, the TUI and `restore` arrive in v0.2.0.

## Usage

```text
reap [PATH] [OPTIONS]

  --older-than <DUR>        regenerable project items only (default 30d)
  -m, --min-size <SIZE>     minimum item size (default 5MB)
  --include-project-data    also list mlruns-style result folders
  --exclude <GLOB>          repeatable
  --max-depth <N>
  --sort <largest|safest>   default: safest
  --json                    machine-readable output
```

```text
$ reap ~/projects --min-size 1MB
RISK          SIZE    AGE  CATEGORY       PATH
safe      11.4 MiB   400d  rust_target    /home/me/projects/rs/target
        regen: cargo build (minutes)
safe      28.6 MiB   200d  python_env     /home/me/projects/ml/.venv
        regen: pip install -r requirements.txt (~2 min)
```

## Why it is safe to point at your home directory

* **Corroboration, not basenames.** `build/`, `dist/`, `target/` and `env/` are
  only candidates when a manifest or marker proves they are artifacts
  (`Cargo.toml` beside `target/`, `pyvenv.cfg` inside a venv, and so on).
* **Git is the source of truth.** `dist/` and `build/` for JavaScript projects
  only match when `git check-ignore` says they are ignored (nested
  `.gitignore`, `.git/info/exclude` and global excludes all honored). Tracked
  files inside a candidate downgrade it to `danger`.
* **Symlinks, junctions and reparse points are never followed.** `.git` is
  never a candidate.
* **WSL2 `/mnt/c` is report-only**, detected by filesystem type.
* `mlruns`-style result folders are hidden unless you ask, and never
  pre-selected.

## Build and test

```sh
cargo build --release
cargo test
```

Requires Rust 1.80+ and `git` on `PATH` for the git-aware tests.

## Known limitations in v0.1.0

* Report-only. No deletion, Trash or restore yet.
* No hardlink collapse on Windows yet (needs `GetFileInformationByHandle`).
* `--caches`, `--dedup` and `--config` are accepted but not implemented.
* Sizes are apparent sizes (`len()`), not allocated blocks.

## Roadmap

See the design brief: v0.2 TUI + Trash + restore, v0.3 caches, v0.4 dedup,
v1.0 config + release binaries.

## License

MIT
