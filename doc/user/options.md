# Options reference

```
disk-hog-backup --source <SOURCE> --destination <DESTINATION> [OPTIONS]
```

Sizes can be given as plain bytes or with a unit, such as `64MiB`, `1GiB` or `500MB`.

## Required

| Option | |
|---|---|
| `-s`, `--source <SOURCE>` | The folder to back up. |
| `-d`, `--destination <DESTINATION>` | The folder holding the backup sets, created if it doesn't exist. Use the same one every time, so that later backups can link to earlier ones. |

## Space

| Option | |
|---|---|
| `--auto-delete` | When the backup disk is too full for the next file, delete old backup sets until there's room. Off by default. See [Running out of space](space-and-auto-delete.md) for which sets it picks and what it never deletes. |

## Deciding what's changed

| Option | |
|---|---|
| `--full-hash` | Read and hash every file, rather than trusting a matching size and modification time to mean it's unchanged. Much slower, as every file is read in full. Use it if something on your system changes files' content but puts their old modification time back, if the source is on a filesystem with coarse timestamps (FAT, exFAT, some network shares) where two quick edits can leave the time unchanged, or occasionally as a thorough check. See [ADR-008](../adr/0008-trust-size-and-mtime.md) for what the default risks. |

## Speed

| Option | Default | |
|---|---|---|
| `--memory-limit <SIZE>` | `64MiB` | Files up to this size are read into memory and hashed before anything is written, so one whose content is already backed up (moved, renamed, touched or a duplicate) is linked without being written. Larger files are written while they're hashed, and replaced by a link afterwards if their content turns out to be backed up already, which wastes the write. Raise it if the stats file shows a lot of waste and you have the memory; one file of up to this size is held in memory at a time. |
| `--flush-interval <SIZE>` | `256MiB` | While copying a file, tell the OS to start writing it out to the backup disk every this many bytes, rather than holding it all in memory until the end. That keeps the rates and ETA true to the disk's speed, and stops a large backup filling memory with unwritten data. `0` turns it off, leaving it all to the OS and the sync at the end. Linux only. |

## Output

The [live dashboard](output.md#the-live-dashboard) is shown when stdout and stderr are both terminals; otherwise the [plain log](output.md#the-plain-log) is printed.

| Option | Default | |
|---|---|---|
| `--tui` | | Show the dashboard even when stdout or stderr isn't a terminal, for example with stdout redirected to a file. It needs stderr to be a terminal; if it can't start, the plain log is printed. |
| `--no-tui` | | Print the plain log, even in a terminal. |
| `--size-check` | | Add up the size of the source before starting even without the dashboard. Only the dashboard shows the percentage and ETA it's for, but the log and stats file get the source's total size and how long it took to add up. |
| `--no-size-check` | off | With the dashboard, don't add up the size of the source before starting. That walk is only for the dashboard's percentage and ETA, so skip it on large sources. The plain log doesn't add it up unless you add `--size-check`. |
| `--dashboard-window <SECONDS>` | `5` | How many seconds the dashboard's "now" figures cover. Shorter reacts faster; longer is steadier. |

## Other

| Option | |
|---|---|
| `-h`, `--help` | Show the options. |
| `-V`, `--version` | Show the version. |

## Exit status

| Status | |
|---|---|
| `0` | The backup completed. |
| `1` | It failed, after printing `Backup failed: …` with the reason. |

Ctrl-C stops it at once, leaving the unfinished set as a `wip_` folder; on Linux and macOS, shells report that as `130`.
