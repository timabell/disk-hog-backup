# AGENTS.md

This file provides guidance to AI coding agents when working with code in this repository.

## Build, Test, and Lint Commands

```bash
cargo build              # Build the project
cargo test               # Run all tests
cargo test <test_name>   # Run a single test
./lint.sh                # Run all linting (fmt, clippy, license check, yamllint)
cargo run -- --source <dir> --destination <dir>  # Run the backup tool
```

## Architecture Overview

Disk Hog Backup is a CLI backup tool written in Rust that creates backups as normal folders with hardlinks for unchanged files. It uses MD5 checksums for file integrity verification.

### Module Structure

- `src/main.rs` - CLI entry point using clap for argument parsing
- `src/backup.rs` - One backup run: load existing sets, create the `wip_` set, copy, sync, rename, save stats
- `src/dhcopy/` - Copying the source into the new set
  - `copy_folder.rs` - Walking the source: ignores, unreadable paths, folders, symlinks
  - `copy_file.rs` - Backing up one file: decide whether it's unchanged, linked by content, or copied
  - `context.rs` - `BackupContext`, the state carried through the walk
  - `data.rs` - Reading, hashing, streaming and sparse writing
  - `link.rs` - Hardlinking, and copying when an inode's link cap is reached
  - `metadata.rs` - Comparing and copying permissions and timestamps
  - `space.rs` - Auto-deleting old sets to make room, just before writing
  - `flush.rs` - Background flushes while writing (Linux)
  - `size_check.rs` - Adding up the source first, for percentage and ETA
  - `ignore_patterns.rs` - `.dhbignore` file parsing
- `src/backup_sets/` - The sets on the backup disk
  - `backup_set.rs` - Listing backup sets, dated by name (a `dhb-set-` folder without a valid date is an error)
  - `set_manager.rs` - Weighted-random deletion for auto-delete
  - `md5_store.rs` - MD5 hash file storage and lookup
  - `existing_sets.rs` - Index of all existing sets' MD5 lists, used to find hardlink sources in any set (not just the latest)
  - `set_namer.rs` - Timestamp-based naming (dhb-set-YYYYMMDD-HHMMSS)
- `src/report/` - What a run measures and reports (ADR-006)
  - `backup_stats/` - `BackupStats`, shared by the copy and output threads; `summary.rs` formats the summary saved with each set
  - `counters.rs` - Time, calls and bytes per operation, and counts per file case
  - `design_report.rs` - Formats the design report and its verdict
  - `environment.rs` - OS, CPU, memory and each disk's storage stack
- `src/output/` - The log and live display (ADR-007): the copy sends one record per file to an output thread
  - `plain.rs` - Plain log lines and a progress line
  - `dashboard/` - The ratatui inline dashboard: `mod.rs` samples the counters into a `View`, `render.rs` draws it (a pure function, tested with made-up numbers)
  - `meminfo.rs` - Data not yet written to disk (Linux)
- `src/disk_space.rs` - Disk space queries using sysinfo crate

### Threading Model

Files are copied on one thread (ADR-006, see `doc/dev/threading.md`). For each file:

1. If size and mtime match the newest earlier copy at the same path, hardlink it without reading (unless `--full-hash`).
2. Files up to `--memory-limit` (64 MiB) are read into memory and hashed, then linked if the content exists in any existing set or earlier in this run, otherwise written from memory.
3. Larger files are read, hashed and written in one pass, then replaced by a link if the content turned out to exist (a wasted write, counted in the report).

Every existing set must have its `<set>.md5` list alongside it or the backup fails before starting.

Every disk call, read, write and hash is timed into `src/report/counters.rs`; wrap new disk calls in `counters.time(Op::..., || ...)` so the design report's time categories still add up to the run time.

## Testing Approach

Tests are outside-in (end-to-end) using `assert_cmd` to run the binary. Tests use `tempfile` for temporary directories. Tests are grouped by topic in `tests/*.rs`, with shared helpers in `tests/common/mod.rs`.

For background on this testing philosophy, see: https://0x5.uk/2024/03/27/why-do-automated-tests-matter/

## Commit Message Prefixes

From `.github/cliff.toml`, these prefixes trigger automatic releases:
- `security:` - Security fixes
- `feat:` - New features
- `fix:` - Bug fixes
- `perf:` - Performance improvements
- `chore:` - Maintenance tasks
- `refactor:` - Code refactoring
- `doc:` - Documentation changes

## Release Process

Releases are automatic on pushes to main when commits contain release-worthy prefixes (above).

- **Version bumping**: Defaults to patch. Add `bump: minor` or `bump: major` as a commit footer to control.
- **Preview release notes**: `./release-notes.sh --preview`
- **View latest release notes**: `./release-notes.sh`

## Design Documents

- `doc/user/` - The user guide; keep it in step with user-visible changes (options, output, what's backed up)
- `doc/adr/` - Architecture Decision Records
- `doc/dev/threading.md` - Threading pipeline diagrams
