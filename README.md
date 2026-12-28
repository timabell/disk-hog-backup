# Disk Hog Backup

- Creates backups as normal folders
	- Because you don't want to need fancy tooling to recover your backups in a panic
- Simple, clear command-line interface (CLI)
- Requires minimal user intervention.
- Subsequent backups share identical files as hardlinks with previous backups
	- Saving space without sacrificing backups as normal files and folders
- Automatic checksums - (but you do need to actually check them)
	- Bit-rot is real!
- No encryption / obfuscation / proprietary binary formats
  - Because LVM+LUKS can do that at the filesystem layer and the last thing you want when restoring is a bunch of files you can't read.
- Automatic space management with `--auto-delete`
	- Just-in-time deletion of old backups when disk space runs low
	- Intelligent weighted-random selection favoring deletion of older backups
	- Preserves temporal distribution of backups over time
	- Keeps as many backup versions as possible in available space
	- Perfect for external USB drives and limited storage scenarios

# ⚠️ This is Beta software ⚠️

I've been using this for my own backups for a while and verifying the backups against source hashes and previous backups, squashing bugs as I go, however this hasn't been widely tested by the community so you MUST ensure you have alternative and current backups before using this software.

As per the A-GPL license (see sections 15 & 16) under which this software is licensed - this software is used entirely at your own risk and comes with no warranty/liability for correct behaviour or data loss.

Please report any issues encountered at <https://github.com/timabell/disk-hog-backup/issues>

It is recommended to follow at a minimum the [3-2-1 backup rule](https://en.wikipedia.org/wiki/Backup#3-2-1_Backup_Rule) to ensure the failure of a single source/backup cannot result in complete data loss, regardless of the backup tools you choose.

# Installation

## Nix flake

A Nix flake wrapping the prebuilt release binary lives on the [`nix` branch](https://github.com/timabell/disk-hog-backup/tree/nix) of this repo. It's auto-updated whenever a release is published.

Run without installing:

```sh
nix run github:timabell/disk-hog-backup/nix -- --help
```

Install into your profile:

```sh
nix profile install github:timabell/disk-hog-backup/nix
```

Reference from a NixOS / home-manager flake:

```nix
inputs.disk-hog-backup.url = "github:timabell/disk-hog-backup/nix";
# then add to environment.systemPackages / home.packages:
#   disk-hog-backup.packages.${pkgs.system}.default
```

The release binary is statically linked (musl), so it runs on NixOS without patching. Supported system: `x86_64-linux`.

# Usage

```
disk-hog-backup --source <SOURCE> --destination <DESTINATION>
```

## Required Arguments

- `--source <SOURCE>`: The directory to back up
- `--destination <DESTINATION>`: The directory where backups will be stored

## Optional Arguments

- `--auto-delete`: Enable automatic deletion of old backups when disk space is low
- `--no-size-check`: Don't add up the size of the source before starting. The size check walks the whole source first so progress can show a percentage and ETA; skip it for large sources or unattended backups where that isn't needed.
- `--full-hash`: Always hash source files to decide whether they changed. By default a file whose size and modification time match its copy in an existing backup set is assumed unchanged and hardlinked without being read. Use this if you don't trust modification times (e.g. tools that change content but restore the old mtime); it is slower as every file is read in full.
- `--memory-limit <SIZE>` (default `64MiB`): Files up to this size are read into memory and hashed before anything is written, so a file whose content is already backed up (moved, renamed, touched, or a duplicate) is linked without being written. Larger files are written while they're hashed, and replaced by a link afterwards if their content turns out to be backed up already.
- `--flush-interval <SIZE>` (default `256MiB`): While copying a file, start writing it out to the backup disk every this many bytes instead of letting the OS hold it all in memory, so the progress rate and ETA reflect the backup disk's real speed. `0` leaves it to the OS and the sync at the end of the backup. Linux only.
- `--no-dashboard`: Print one plain line per file instead of the live dashboard. The dashboard (progress and the most recent files, redrawn in place at the bottom of the terminal, with the log scrolling above it) is only shown when stdout and stderr are both terminals, so redirected or piped output is always plain lines.
- `--dashboard-window <SECONDS>` (default `5`): How far back the dashboard's "now" rates look.

# Examples

## Backing up your home directory to an external drive

```bash
# Back up your documents to an external drive
disk-hog-backup --source /home/username/Documents --destination /media/username/ExternalDrive/backups

# Back up your entire home directory
disk-hog-backup --source /home/username --destination /media/username/ExternalDrive/backups
```

## Using Auto-Delete for Limited Storage

When backing up to external drives or limited storage devices, use the `--auto-delete` flag to automatically manage space:

```bash
# Automatically delete old backups when space runs low
disk-hog-backup --source /home/username/Documents \
                --destination /media/username/ExternalDrive/backups \
                --auto-delete
```

### How Auto-Delete Works

The `--auto-delete` feature intelligently manages disk space by:

1. **Just-in-time detection**: Before copying each file, checks if there's sufficient space available
2. **Smart deletion**: When space is low, automatically deletes old backup sets using a weighted-random algorithm that:
   - Favors deletion of older backups
   - Preserves good temporal distribution across all backups
   - Handles irregular backup schedules gracefully
   - Always keeps at least one previous backup (for hard-linking)
3. **Transparent operation**: Shows clear messages when auto-deletion occurs, including which backup set was deleted

**Example scenario**: Backing up to a 100MB external drive with 10MB files:
- First backup: Creates backup set #1 (10MB used)
- Second backup: Creates backup set #2 (20MB used - files hard-linked where unchanged)
- Continues until disk is nearly full...
- When space runs low: Automatically deletes oldest backup set before copying next file
- Result: Maintains as many backup versions as possible within available space

See [ADR-004](doc/adr/0004-automatic-space-management-and-testing-strategy.md) for implementation details.

## Scheduled Backups with cron

To run backups automatically, you can add a cron job:

```bash
# Edit your crontab
crontab -e

# Add a line to run backups daily at 2 AM
0 2 * * * /usr/local/bin/disk-hog-backup --source /home/username --destination /media/username/ExternalDrive/backups

# Or with auto-delete for limited storage
0 2 * * * /usr/local/bin/disk-hog-backup --source /home/username --destination /media/username/ExternalDrive/backups --auto-delete
```

# Verifying Backups

Disk Hog Backup creates MD5 checksums of all backed-up files, making it easy to verify the integrity of your backups using standard tools. The checksums are stored in a file called `disk-hog-backup-hashes.md5`, and a checksum of this file is stored in `disk-hog-backup-hashes.md5.md5`.

To verify your backups:

1. First, verify the integrity of the checksums file itself:

```bash
cd /path/to/backup/set
md5sum -c disk-hog-backup-hashes.md5.md5
# Should output: disk-hog-backup-hashes.md5: OK
```

2. Then verify all files in the backup:

```bash
cd /path/to/backup/set
md5sum -c disk-hog-backup-hashes.md5
# Will check all files listed in the disk-hog-backup-hashes.md5 file
```

This allows you to detect any file corruption that might have occurred since the backup was created.

# Spotting lost/corrupt files (bit-rot)

If you accidentally delete a file or it becomes corrupted on your source disk before, it might be rotated out of your backups and lost forever before you realize.

My solution to this is supported by the hash files generated by disk-hog-backup but is not part of the tool itself. The way I deal with it is that once the backup has completed and generated new hashes for everything that was backed up, I run my [awol-hashes.sh](https://gist.github.com/timabell/f7f776c7f0792ea13ef44798082b9935) shell script, which diffs the most recent checksums with the previous backup's checksums.

This tool uses [my fork of md5-tools](https://github.com/timabell/md5-tools) and a little utility called [paths2html](https://github.com/timabell/paths2html) that I created to generate an collapsible view of every hash (i.e. file contents) that once existed but is no longer anywhere in the latest backup set.

By reviewing the generated list of missing hashes I can quickly spot any unexpected lost data and see areas of change due to intentional modification/deletion.

# Tips

- Mount your external drive to a consistent location for scheduled backups
- Use `.dhbignore` files (see below) to exclude temporary files and large directories you don't need to back up
- Check the backup logs periodically to ensure everything is working correctly
- Periodically verify your backups using the md5sum commands above to ensure data integrity
- For limited storage devices (external USB drives, etc.), use `--auto-delete` to maximize the number of backup versions that fit
- The `--auto-delete` feature is opt-in to prevent surprise deletions - only enable it when you understand the behavior

# Performance reports

Each run writes a stats file next to the backup set (`dhb-set-…-stats.txt`), kept even when auto-delete removes the set. It ends with a **Design Report** section: the environment (OS, CPU, memory, each disk's storage stack), the settings, what happened to the files, where the time went, how many calls each disk got and how long they took, and a verdict on what's limiting the speed. The same report is printed at the end of the run.

That section holds no file paths and no host name, so it's safe to paste into a GitHub issue. Reports from different hardware are how the copy pipeline gets tuned (see [ADR-006](doc/adr/0006-copy-pipeline-design.md)), so please share one using the [performance report template](https://github.com/timabell/disk-hog-backup/issues/new?template=performance-report.md), especially from a setup unlike an SSD backing up to a USB hard disk.

# Ignoring Files

Disk Hog Backup supports ignoring files and directories using `.dhbignore` files. These files work similarly to `.gitignore` files, allowing you to specify patterns for files and directories that should be excluded from the backup.

## Creating a .dhbignore File

Create a file named `.dhbignore` in the source folder. The ignore patterns will apply to that directory and all its subdirectories.

You can also put `.dhbignore` files in subfolders. Their patterns apply only within that subfolder, on top of the patterns from the folders above it. Patterns starting with `/` (or with a `/` in the middle) are relative to the folder containing the `.dhbignore` file they are in.

## Ignore Patterns

The `.dhbignore` file supports the following pattern syntax:

- `#` for comments
- `*` as a wildcard (e.g., `*.tmp` ignores all files with the .tmp extension). It does not match across a `/`
- `?` to match any single character
- `[...]` to match one character from a set (e.g., `[Tt]rash` matches `Trash` and `trash`), including ranges (`[0-9]`) and negation (`[!a]` matches any character except `a`)
- `/` at the start or in the middle of a pattern to match relative to the source folder only (e.g., `/tmp` or `.local/share/Trash`); otherwise the pattern matches a file or folder name at any depth
- `/` at the end of a pattern to match directories (e.g., `build/` ignores the build directory)
- `!` at the beginning of a pattern to negate a previous pattern (e.g., `!important.log` includes important.log even if it matches a previous pattern like `*.log`)

## Example .dhbignore File

```
# ignore anywhere
.cache/
.thumbnails/

# ignore at root of source only
/.asdf
/.dbus
/.dropbox
/.gvs
/.hplip
/.java
/.local/share/Trash/
/.npm
/.nuget
/VirtalBox VMs
/docker
/no-sync

# ignore flatpack installs
/.var/app

# ignore Virtual disk images anywhere
*.vdi


# This is ~/tmp not actually /tmp
/tmp

# Log files, except important ones
*.log
!important.log
```

# Inspiration

* http://www.mikerubel.org/computers/rsync_snapshots/
* http://rsnapshot.org/
* `rsync --link-dest` hardlink to files in DIR when unchanged
* [BackInTime](https://backintime.readthedocs.io/)
* My own [verify/rehash scripts](https://gist.github.com/timabell/f70f34f8933b2abaf42789f8afdbd7d5)

# Development

See [doc/dev/development.md](doc/dev/development.md) for build instructions, testing, release process, and code design.

# Alternative tools

* [rclone](https://github.com/rclone/rclone) - focus on cloud sync but can presumably do local too
* [restic](https://github.com/restic/restic) - encrypted backups on local & cloud
