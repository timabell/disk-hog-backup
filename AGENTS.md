# AGENTS.md

This file provides guidance to AI coding agents when working with code in this repository.

## Build, Test, and Lint Commands

```bash
cargo build              # Build the project
cargo test               # Run all tests
cargo test <test_name>   # Run a single test
./lint.sh                # Run all linting (fmt, clippy, license check, yamllint)
cargo run -- --source <dir> --destination <dir>            # Run it: the dashboard in a terminal
cargo run -- --source <dir> --destination <dir> --no-tui   # Run it with the plain log
```

## Architecture Overview

Disk Hog Backup is a backup tool written in Rust that creates backups as normal folders with hardlinks for unchanged files. It uses MD5 checksums for file integrity verification.

### Crates

A Cargo workspace. The engine knows nothing about how it's shown, so other frontends (a desktop app later) can drive it.

- `crates/core/` (`disk-hog-backup-core`) - The backup engine. Never prints or reads input: `backup()` takes a `Frontend`, sends `Event`s to the frontend, and returns a `BackupResult` or a typed `BackupError`. No terminal or UI dependencies.
- `crates/cli/` (`disk-hog-backup`) - The command. `main.rs` picks the frontend: the dashboard when stdout and stderr are both terminals (or `--tui`), else the plain log (or `--no-tui`); only the dashboard has the source added up first, unless `--size-check` or `--no-size-check` says otherwise. Also the options (`args.rs`), the plain frontend, just the log's lines (`plain.rs`), and running a backup, the summary, the warnings again and the exit status (`run.rs`). The end-to-end tests are here.

### Module Structure (core)

- `backup.rs` - One backup run: load existing sets, create the `wip_` set, copy, sync, rename, save stats
- `options.rs` - `BackupOptions` and their defaults
- `events.rs` - `Event`: what a run tells its frontend
- `frontend.rs` - The `Frontend` trait, and `Silent`
- `output.rs` - The output thread that hands events to the frontend, and the `Log` the engine sends them through (ADR-007)
- `error.rs` - `BackupError`; inside the engine it travels as an `io::Error`'s payload
- `context.rs` - `BackupContext`, the state carried through the walk, and `CopyConfig`
- `source/` - The source being backed up
  - `walk.rs` - Walking the source: ignores, unreadable paths, folders, symlinks
  - `ignore_patterns.rs` - `.dhbignore` file parsing
  - `size_check.rs` - Adding up the source first, for percentage and ETA
- `file/` - Backing up one file
  - `backup_file.rs` - Decide whether it's unchanged, linked by content, or copied, and do it
  - `find_copies.rs` - The existing copies a file could be linked to, best first, and its file case
  - `data.rs` - Reading and hashing, into memory or streamed, and writing the copy
  - `write.rs` - Writing a new copy, sparse, with background flushes, counting the writes
  - `link.rs` - Hardlinking, and copying when an inode's link cap is reached
  - `metadata.rs` - Comparing and copying permissions and timestamps
- `backup_disk/` - The disk being backed up to
  - `make_room.rs` - Auto-deleting old sets to make room, just before writing
  - `flush.rs` - Background flushes while writing (Linux)
  - `sync.rs` - Making everything written durable before and after the set is renamed
- `backup_sets/` - The sets on the backup disk
  - `set_name.rs` - Set names (dhb-set-YYYYMMDD-HHMMSS, and the `wip_` prefix): making one, and reading back its date
  - `backup_set.rs` - Listing backup sets, dated by name (a `dhb-set-` folder without a valid date is an error)
  - `choose_set_to_delete.rs` - Which set auto-delete removes next, weighted-random
  - `delete_set.rs` - Deleting a set, keeping its stats and log
  - `md5_store.rs` - Each set's MD5 list: loading, looking up, saving, and its checksum
  - `md5_line.rs` - One line of an MD5 list, in `md5sum`'s format with its escapes
  - `existing_sets.rs` - Index of all existing sets' MD5 lists, used to find hardlink sources in any set (not just the latest)
- `report/` - What a run measures and reports (ADR-006)
  - `backup_stats/` - `BackupStats`, shared by the copy and output threads, and sampled by frontends for progress; `summary.rs` formats the summary saved with each set; `skipped.rs` and `current_file.rs` are what the dashboard reads of them
  - `op.rs` - The operations a run's time is split into
  - `file_case.rs` - What had happened to each file since the last backup
  - `counters.rs` - Time, calls and bytes per operation, and counts per file case
  - `design_report.rs` - Formats the design report and its verdict
  - `log/lines.rs` - Each event as lines of text, as the plain output prints them
  - `log/file.rs` - The `<set>.log` file the run writes those lines to, ending with the summary or the error and the warnings
  - `environment.rs` - OS, CPU, memory and each disk's storage stack
- `disk/` - The disks read from and written to
  - `space.rs` - Size and free space
  - `identity.rs` - Which physical disk a path is on (device, UUID, label)
  - `mount.rs` - Finding the mounted disk a path is on

In the cli, `dashboard/` is the ratatui inline dashboard: `mod.rs` samples the counters into a `View`, `render.rs` draws it (a pure function, tested with made-up numbers); `units.rs` is its numbers as text; `meminfo.rs` is data not yet written to disk (Linux).

### Threading Model

Files are copied on one thread (ADR-006, see `doc/dev/threading.md`). For each file:

1. If size and mtime match the newest earlier copy at the same path, hardlink it without reading (unless `--full-hash`).
2. Files up to `--memory-limit` (64 MiB) are read into memory and hashed, then linked if the content exists in any existing set or earlier in this run, otherwise written from memory.
3. Larger files are read, hashed and written in one pass, then replaced by a link if the content turned out to exist (a wasted write, counted in the report).

Every existing set must have its `<set>.md5` list alongside it or the backup fails before starting.

Every disk call, read, write and hash is timed into `crates/core/src/report/counters.rs`; wrap new disk calls in `counters.time(Op::..., || ...)` so the design report's time categories still add up to the run time.

## Testing Approach

Tests are outside-in (end-to-end) using `assert_cmd` to run the binary. Tests use `tempfile` for temporary directories. Tests are grouped by topic in `crates/cli/tests/*.rs`, with shared helpers in `crates/cli/tests/common/mod.rs`.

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
