# Options reference

```
disk-hog-backup     --source <SOURCE> --destination <DESTINATION> [OPTIONS]
disk-hog-backup-tui --source <SOURCE> --destination <DESTINATION> [OPTIONS]
```

Both commands take every option here, except the dashboard's, which only `disk-hog-backup-tui` has. The desktop app, `disk-hog-backup-desktop`, has tick boxes for `--auto-delete`, `--no-size-check` and `--full-hash`, and uses the defaults for the rest.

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
| `--no-size-check` | off | Don't add up the size of the source before starting. That walk is only for the progress percentage and ETA, so skip it on large sources, or for unattended backups. |

## Dashboard (`disk-hog-backup-tui` only)

| Option | Default | |
|---|---|---|
| `--dashboard-window <SECONDS>` | `5` | How many seconds the [dashboard](output.md#the-live-dashboard)'s "now" figures cover. Shorter reacts faster; longer is steadier. |

For plain lines instead of the dashboard, run `disk-hog-backup`. `disk-hog-backup-tui` prints them too when stdout and stderr aren't both terminals.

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
| `130` | It was stopped with Ctrl-C. The unfinished set is left as a `wip_` folder. |
