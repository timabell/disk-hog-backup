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
- `src/backup.rs` - High-level backup orchestration
- `src/dhcopy/` - Core copying logic
  - `copy_folder.rs` - Recursive folder traversal and auto-delete logic
  - `copy_file.rs` - Backing up one file: link, write from memory, or stream
  - `ignore_patterns.rs` - `.dhbignore` file parsing
- `src/backup_sets/` - Backup set management
  - `backup_set.rs` - Finding and managing backup sets
  - `set_manager.rs` - Weighted-random deletion for auto-delete
  - `md5_store.rs` - MD5 hash file storage and lookup
  - `existing_sets.rs` - Index of all existing sets' MD5 lists, used to find hardlink sources in any set (not just the latest)
  - `backup_stats.rs` - Statistics collection and reporting
  - `set_namer.rs` - Timestamp-based naming (dhb-set-YYYYMMDD-HHMMSS)
- `src/report/` - The design report (ADR-006): what a run measures
  - `counters.rs` - Time, calls and bytes per operation, and counts per file case
  - `design_report.rs` - Formats the report and its verdict
  - `environment.rs` - OS, CPU, memory and each disk's storage stack
- `src/output/` - The log and live display (ADR-007): the copy sends one record per file to an output thread
  - `plain.rs` - Plain log lines and a progress line
  - `dashboard.rs` - The ratatui inline dashboard, drawn from a `View` so it can be tested with made-up numbers
- `src/disk_space.rs` - Disk space queries using sysinfo crate

### Threading Model

Files are copied on one thread (ADR-006, see `doc/threading.md`). For each file:

1. If size and mtime match the newest earlier copy at the same path, hardlink it without reading (unless `--full-hash`).
2. Files up to `--memory-limit` (64 MiB) are read into memory and hashed, then linked if the content exists in any existing set or earlier in this run, otherwise written from memory.
3. Larger files are read, hashed and written in one pass, then replaced by a link if the content turned out to exist (a wasted write, counted in the report).

Every existing set must have its `<set>.md5` list alongside it or the backup fails before starting.

Every disk call, read, write and hash is timed into `src/report/counters.rs`; wrap new disk calls in `counters.time(Op::..., || ...)` so the design report's time categories still add up to the run time.

## Testing Approach

Tests are outside-in (end-to-end) using `assert_cmd` to run the binary. Tests use `tempfile` for temporary directories. See `tests/end_to_end_tests.rs`.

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

- `doc/adr/` - Architecture Decision Records
- `doc/threading.md` - Threading pipeline diagrams
