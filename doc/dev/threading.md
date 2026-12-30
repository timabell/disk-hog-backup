# Threading Architecture

Disk Hog Backup copies on **one thread**, as decided in [ADR-006](../adr/0006-copy-pipeline-design.md). The operating system's read-ahead and write-back already overlap disk work with the program's own, so the copy path has no reader, hasher or writer threads, no channels and no cancel flag.

The multi-threaded pipeline this replaced (a reader, hasher and writer thread per file, from [ADR-001](../adr/0001-streaming-copy-and-md5.md)) is described in this file's history, as of commit [9d33dbb](https://github.com/timabell/disk-hog-backup/blob/9d33dbbe4e044b9c86910b161986614db8f84059/doc/threading.md).

## Per file

From `crates/core/src/file/backup_file.rs`:

```mermaid
flowchart TD
    a[Source metadata,<br/>from the folder walk] --> b{Same size and mtime as<br/>the newest earlier copy?}
    b -- yes --> c[Link to it]
    b -- no --> d{Up to the<br/>memory limit?}
    d -- yes --> e[Read into memory<br/>and hash]
    e --> f{Content already in an<br/>earlier set or this run?}
    f -- yes --> g[Link to it]
    f -- no --> h[Write from memory]
    d -- no --> i[Read, hash and write<br/>in one pass]
    i --> j{Content already in an<br/>earlier set or this run?}
    j -- yes --> k[Link beside the copy,<br/>rename over it<br/>wasted write]
    j -- no --> l[Keep the copy]
```

- `--full-hash` skips the size and mtime check, so every file is hashed.
- The memory limit is `--memory-limit`, 64 MiB by default.
- Content is looked for at the same path first (touched or reverted files), then anywhere in an earlier set (moved or renamed), then among files already backed up in this run (duplicates).
- A link that fails because the inode has too many links falls back to a copy.
- Holes (all-zero 4 KiB blocks) are skipped when writing, so sparse files stay sparse ([ADR-005](../adr/0005-sparse-file-preservation.md)).

## Measurement

Every call to either disk, every read, write and hash, is timed into the design report's counters (`crates/core/src/report/counters.rs`). With one thread, the time categories add up to the run time, so the report shows where it went. The report's verdict says how much a hasher thread or a source/destination thread pair could save at most, which is how to tell whether to bring threads back.

## Output thread

The copy thread doesn't print. It sends one record per file (and any messages) into a bounded buffer, and an output thread writes them: as plain buffered lines, or as the live dashboard of [ADR-007](../adr/0007-live-dashboard.md) when stdout and stderr are both terminals. The output thread redraws every 200ms, reading the design report's counters and the current file from shared state; it never touches either disk, so the copy path stays single-threaded. If the buffer fills, the copy waits rather than dropping log lines.
