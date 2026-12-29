# Getting started

## Install

### Release binary

The [releases page](https://github.com/timabell/disk-hog-backup/releases) has, for each platform, an archive of the two commands and an archive of the desktop app:

| Platform | Commands | Desktop app |
|---|---|---|
| Linux (x86_64) | `disk-hog-backup-linux-x86_64.tar.gz` | `disk-hog-backup-desktop-linux-x86_64.tar.gz` |
| Windows (x86_64) | `disk-hog-backup-windows-x86_64.zip` | `disk-hog-backup-desktop-windows-x86_64.zip` |
| macOS (Apple Silicon) | `disk-hog-backup-macos-aarch64.tar.gz` | `disk-hog-backup-desktop-macos-aarch64.tar.gz` |
| macOS (Intel) | `disk-hog-backup-macos-x86_64.tar.gz` | `disk-hog-backup-desktop-macos-x86_64.tar.gz` |

Unpack it and put the programs on your `PATH`, for example on Linux or macOS:

```sh
tar -xzf disk-hog-backup-linux-x86_64.tar.gz
sudo mv disk-hog-backup disk-hog-backup-tui /usr/local/bin/
```

The Linux commands are statically linked (musl), so they don't depend on your distribution's libraries.

The binaries aren't signed. On macOS, which blocks unsigned programs that were downloaded, clear the quarantine flag after unpacking: `xattr -d com.apple.quarantine disk-hog-backup*`. On Windows, SmartScreen may ask you to confirm the first time ("More info", then "Run anyway").

### Nix

A flake wrapping the release binary lives on the [`nix` branch](https://github.com/timabell/disk-hog-backup/tree/nix), updated with every release:

```sh
nix run github:timabell/disk-hog-backup/nix -- --help     # run without installing
nix profile install github:timabell/disk-hog-backup/nix   # install into your profile
```

In a NixOS or home-manager flake:

```nix
inputs.disk-hog-backup.url = "github:timabell/disk-hog-backup/nix";
# then add to environment.systemPackages / home.packages:
#   disk-hog-backup.packages.${pkgs.system}.default
```

### From source

With a Rust toolchain installed: `cargo install --git https://github.com/timabell/disk-hog-backup disk-hog-backup disk-hog-backup-tui` (or just one of them). The desktop app needs the system webview's libraries to build (see the [developer docs](../dev/development.md#the-desktop-app)), then `cargo install --git https://github.com/timabell/disk-hog-backup disk-hog-backup-desktop`.

### Three ways to run it

They all back up in exactly the same way. The two commands take the same options:

- **`disk-hog-backup`** prints a plain log, a line per file, with a one-line progress display under it in a terminal. Use it from scripts, cron and timers, or if you prefer it.
- **`disk-hog-backup-tui`** shows a [live dashboard](output.md#the-live-dashboard) of the run in the terminal, under the log. Without a terminal it prints the same plain log as `disk-hog-backup`.

- **`disk-hog-backup-desktop`** is a desktop app. Choose the folder to back up and the backup disk's folder (type them, or pick them with "Choose…"), tick any options, and press "Back up". It shows the progress and the log, and "Stop" stops after the file it's on, like Ctrl-C. It has the options most often wanted (`--auto-delete`, `--no-size-check` and `--full-hash`); the others keep their defaults. It needs the system's webview (WebKitGTK on Linux; Windows and macOS have theirs built in), and takes no command-line options.

The two commands are in one release archive, and the desktop app is in another. The examples here use `disk-hog-backup`; use `disk-hog-backup-tui` for the dashboard.

### Platforms

It's built and tested on Linux, Windows and macOS, and used most on Linux. Some things differ by platform:

- **Linux only:** background flushes (`--flush-interval`), the dashboard's figure for data not yet written to disk, and the backup disk's UUID and label in the stats file.
- **Linux and macOS:** permissions are backed up, sparse files stay sparse, and the end of a run waits for everything to reach the disk. On macOS that wait is for every disk, not just the backup disk.
- **Windows:** symlinks and junctions are only backed up if Windows lets you make them (Developer Mode, or run as an administrator); otherwise each is skipped with a warning. The end of a run doesn't wait for the data to reach the disk, as only an administrator can ask Windows to do that, so use "Safely Remove Hardware" or "Eject" before unplugging the backup disk.

## Your first backup

Plug in and mount the backup disk, then:

```sh
disk-hog-backup --source ~/Documents --destination /media/$USER/backup-disk/backups
```

- `--source` is the folder to back up. Everything inside it is backed up, except what [`.dhbignore` files](ignoring-files.md) exclude.
- `--destination` is the folder to keep backups in. It's created if it doesn't exist. Use the same destination every time: earlier backups there are what later ones link to.

The first backup copies everything, so it takes as long as copying the whole source. Later backups only read and write what changed, and are usually much faster.

It never asks questions, so it can run unattended. To watch it with a live dashboard, run `disk-hog-backup-tui` with the same options instead. Ctrl-C stops it after the file it's on, leaving the unfinished set as a [`wip_` folder](how-it-works.md#interrupted-backups); press it again to stop at once.

## What's on the backup disk

After two backups the destination looks like this:

```
backups/
├── dhb-set-20261227-091500/            the first backup: an ordinary copy of the source
├── dhb-set-20261227-091500.md5         MD5 of every file in it
├── dhb-set-20261227-091500.md5.md5     MD5 of that list, to check the list itself
├── dhb-set-20261227-091500-stats.txt   what the run did, how long it took, and why
├── dhb-set-20261228-091500/            the second backup: also a complete copy
├── dhb-set-20261228-091500.md5
├── dhb-set-20261228-091500.md5.md5
└── dhb-set-20261228-091500-stats.txt
```

- Each `dhb-set-YYYYMMDD-HHMMSS` folder is a **backup set**: a complete copy of the source as it was then, named by the time the backup started, in UTC.
- Files that were the same in both backups are hardlinks: two names for the same data on the disk, so the second set only takes space for what changed. `du -sh backups/*` counts each shared file once, against the first set it appears in, so each later set's figure is roughly what it added.
- While a backup is running its folder is called `wip_dhb-set-…`. It's renamed when the backup completes, so a folder without `wip_` is always a finished backup. See [How it works](how-it-works.md#interrupted-backups).
- The `.md5` files let you check the backup with standard tools; see [Verifying and restoring](verifying-and-restoring.md). **Keep them with their set:** a set whose `.md5` list is missing stops the next backup (see [Troubleshooting](troubleshooting.md#a-set-has-no-md5-list)).

## Running it on a schedule

Backups only help if they happen. Mount the backup disk at the same place each time (an `/etc/fstab` entry, or your desktop's automount), then schedule the backup.

With cron (`crontab -e`), daily at 2am:

```
0 2 * * * /usr/local/bin/disk-hog-backup --source /home/me --destination /media/me/backup-disk/backups --auto-delete >> /home/me/disk-hog-backup.log 2>&1
```

With a systemd user timer, in `~/.config/systemd/user/disk-hog-backup.service`:

```ini
[Unit]
Description=Disk Hog Backup

[Service]
Type=oneshot
ExecStart=/usr/local/bin/disk-hog-backup --source %h --destination /media/me/backup-disk/backups --auto-delete
```

and `~/.config/systemd/user/disk-hog-backup.timer`:

```ini
[Unit]
Description=Daily Disk Hog Backup

[Timer]
OnCalendar=daily
Persistent=true

[Install]
WantedBy=timers.target
```

then `systemctl --user enable --now disk-hog-backup.timer`. The log is in `journalctl --user -u disk-hog-backup`.

Points to check for unattended backups:

- **`--auto-delete`** stops a full disk from failing the backup, by deleting old backups to make room. Read [what it deletes](space-and-auto-delete.md) before turning it on.
- **The disk isn't mounted.** The destination folder is created if it doesn't exist, so if the disk isn't mounted the backup goes into the empty mount point on your main disk instead, and may fill it. Check first, for example `mountpoint -q /media/me/backup-disk && disk-hog-backup …`.
- **Exit status.** It exits with status 1 and prints `Backup failed: …` if the backup fails, so cron mail or a systemd `OnFailure=` can tell you.
- **`--no-size-check`** saves adding up the source first, which only matters for the progress percentage and ETA.
