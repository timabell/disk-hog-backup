# Disk Hog Backup

- Creates backups as normal folders
	- Because you don't want to need fancy tooling to recover your backups in a panic
- Simple, clear command-line interface (CLI)
- Requires minimal user intervention.
- Subsequent backups share identical files as hardlinks with previous backups
	- Saving space without sacrificing backups as normal files and folders
	- Including files that were moved, renamed, touched or duplicated
- Automatic checksums - (but you do need to actually check them)
	- Bit-rot is real!
- No encryption / obfuscation / proprietary binary formats
  - Because LVM+LUKS can do that at the filesystem layer and the last thing you want when restoring is a bunch of files you can't read.
- Automatic space management with `--auto-delete`
	- Just-in-time deletion of old backups when disk space runs low
	- Weighted-random selection that thins out backups taken close together, keeping the rest spread out over time
	- Keeps as many backup versions as possible in available space
- A plain log for scripts, or a live dashboard in the terminal (`disk-hog-backup-tui`), and a design report afterwards of where the time went

# ⚠️ This is Beta software ⚠️

I've been using this for my own backups for a while and verifying the backups against source hashes and previous backups, squashing bugs as I go, however this hasn't been widely tested by the community so you MUST ensure you have alternative and current backups before using this software.

As per the A-GPL license (see sections 15 & 16) under which this software is licensed - this software is used entirely at your own risk and comes with no warranty/liability for correct behaviour or data loss.

Please report any issues encountered at <https://github.com/timabell/disk-hog-backup/issues>

It is recommended to follow at a minimum the [3-2-1 backup rule](https://en.wikipedia.org/wiki/Backup#3-2-1_Backup_Rule) to ensure the failure of a single source/backup cannot result in complete data loss, regardless of the backup tools you choose.

# Installation

Download the binaries for Linux, Windows or macOS from the [releases page](https://github.com/timabell/disk-hog-backup/releases), or use the Nix flake:

```sh
nix run github:timabell/disk-hog-backup/nix -- --help
```

See [Getting started](doc/user/getting-started.md#install) for more ways to install.

# Usage

```sh
disk-hog-backup --source ~/Documents --destination /media/$USER/backup-disk/backups
```

Or run `disk-hog-backup-tui` with the same options to watch it on a live dashboard in the terminal.

Run it again whenever you want another backup: each run makes a new complete, browsable backup set in the destination, and only takes space for what changed. Add `--auto-delete` to delete old backups automatically when the disk fills up. Run `disk-hog-backup --help`, or see the [options reference](doc/user/options.md), for every option.

# User guide

The [user guide](doc/user/README.md) covers:

- [Getting started](doc/user/getting-started.md): installing, your first backup, what's on the backup disk, running it on a schedule
- [How it works](doc/user/how-it-works.md): backup sets, hardlinks, how unchanged files are recognised, and what is and isn't backed up
- [Metadata: the trade-off for space](doc/user/metadata-trade-off.md): why modification times and permissions in older backups can be newer than the backup, a deliberate choice of content and space over exact metadata
- [Ignoring files](doc/user/ignoring-files.md) with `.dhbignore`
- [Running out of space and `--auto-delete`](doc/user/space-and-auto-delete.md)
- [Verifying and restoring](doc/user/verifying-and-restoring.md), including spotting lost or corrupted files
- [What you see while it runs](doc/user/output.md): the dashboard, the log, and the stats file
- [Options reference](doc/user/options.md)
- [Troubleshooting](doc/user/troubleshooting.md)

# Performance reports

Each run's stats file (`dhb-set-…-stats.txt`, beside the set) ends with a design report of where the time went. It holds no paths or host name, so it's safe to share. Reports from different hardware are how the tool gets tuned ([ADR-006](doc/adr/0006-copy-pipeline-design.md)), so please share one using the [performance report template](https://github.com/timabell/disk-hog-backup/issues/new?template=performance-report.md), especially from a setup unlike an SSD backing up to a USB hard disk. See [The design report](doc/user/output.md#the-design-report).

# Inspiration

* http://www.mikerubel.org/computers/rsync_snapshots/
* http://rsnapshot.org/
* `rsync --link-dest` hardlink to files in DIR when unchanged
* [BackInTime](https://backintime.readthedocs.io/)
* My own [verify/rehash scripts](https://gist.github.com/timabell/f70f34f8933b2abaf42789f8afdbd7d5)

# Development

See [doc/dev/development.md](doc/dev/development.md) for build instructions, testing, release process, and code design.

For a guided walk through the code, open the project in VS Code with the [CodeTour](https://marketplace.visualstudio.com/items?itemName=vsls-contrib.codetour) extension and start "A tour of disk-hog-backup" ([`.tours/disk-hog-backup.tour`](.tours/disk-hog-backup.tour)). It's written for anyone curious about how it works, not just contributors.

# Alternative tools

* [rclone](https://github.com/rclone/rclone) - focus on cloud sync but can presumably do local too
* [restic](https://github.com/restic/restic) - encrypted backups on local & cloud
