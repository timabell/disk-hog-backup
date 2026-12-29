# Troubleshooting

If something here doesn't help, please [open an issue](https://github.com/timabell/disk-hog-backup/issues) with the error and, if you have one, the design report from the end of the stats file (it holds no paths or host name).

## A set has no MD5 list

The backup stops before starting with:

```
Backup failed: Backup set …/dhb-set-… has no readable MD5 list at …/dhb-set-….md5: … It is needed for hardlinking. Restore or regenerate it, or move the set out of the backup folder.
```

Every backup set needs its `<set>.md5` beside it: later backups find content to link to through those lists, and without one a set can't be linked to or checked. This usually means a set's `.md5` file was deleted, or a set folder was copied onto the disk without it.

- If you still have the `.md5` file elsewhere, put it back beside the set.
- Otherwise, if you don't need the set, delete its folder, or move it out of the backup folder (see [Deleting backups yourself](space-and-auto-delete.md#deleting-backups-yourself)).
- Or, to keep the set, make a new list from its files. This trusts the files as they are now:

  ```sh
  cd /media/me/backup-disk/backups
  set=dhb-set-20260314-020000
  (cd "$set" && find . -type f -printf '%P\0' | xargs -0 md5sum) > "$set.md5"
  md5sum "$set.md5" > "$set.md5.md5"
  ```

## A set folder's name isn't a date

```
Backup failed: 'dhb-set-old' is not a valid backup set name (expected dhb-set-YYYYMMDD-HHMMSS), in …. Rename it to its date, or move it out of the backup folder.
```

Every folder in the backup folder whose name starts with `dhb-set-` must be a set named by its date, because sets are dated by their names: that's how the newest is found to link to, and how `--auto-delete` chooses what to delete. A folder like this is usually a set renamed by hand. Rather than quietly ignoring it, so that it's neither linked to nor ever deleted, the backup stops before it starts.

Rename it back to `dhb-set-YYYYMMDD-HHMMSS` (UTC), renaming its `.md5` and `.md5.md5` files to match and changing the file name inside the `.md5.md5`; or move it, with its `.md5` files, out of the backup folder. To keep a set with a name of your own, keep it somewhere else.

## The backup disk is full

Without `--auto-delete`, the backup fails with "No space left on device" and leaves a `wip_` folder. Delete old sets, delete the `wip_` folder, and run it again, or use `--auto-delete`.

With `--auto-delete`, `Backup disk is full: … auto-delete has no backup sets left to delete` means only the most recent set is left and there's still no room. The disk is too small for what's being backed up: use a bigger one, or [ignore](ignoring-files.md) more. See [Running out of space](space-and-auto-delete.md).

## A `wip_dhb-set-…` folder was left behind

A backup was interrupted: stopped with Ctrl-C, killed, out of space, or the disk was unplugged. The folder is incomplete. Later backups ignore it and `--auto-delete` doesn't delete it. Delete it yourself when you've checked you don't need anything in it. See [Interrupted backups](how-it-works.md#interrupted-backups).

## Files listed as inaccessible

`Skipping inaccessible file (permission denied): …` during the backup, and a list at the end. The user running the backup couldn't read them, so they weren't backed up. The rest of the backup carries on. Run the backup as a user who can read them, fix their permissions, or [ignore](ignoring-files.md) them to stop the warning.

## Files listed as vanished

They were deleted between being listed and being read, usually temporary files. Nothing to do, unless they're files you expected to be backed up.

## A changed file wasn't backed up

If you changed a file and the backup linked the old copy (the log says `unchanged`), its size and modification time were the same as before. Something changed the content and kept, or put back, the old modification time. Run with `--full-hash` to read every file. See [ADR-008](../adr/0008-trust-size-and-mtime.md).

## Modification times in an old backup are later than the backup

Expected: hardlinked copies share their metadata. See [Metadata: the trade-off for space](metadata-trade-off.md).

## Every backup copies everything again

- Check you're using the same `--destination` each time: backups only link to sets in the same folder.
- Check the backup disk's filesystem supports hardlinks (ext4, btrfs, XFS, NTFS and APFS do; FAT and exFAT don't).
- If files show as `touched`, something is changing their modification times. They're still linked, not copied, but each is read in full.

## The backup is slow

Read the design report at the end of the stats file: the time section and verdict say where the time went.

- **Mostly backup disk metadata**, with milliseconds per call: the backup disk is a hard disk, seeking between files. Normal for many small files; an SSD as the backup disk helps most.
- **Mostly hashing or source reads**: files are being read. Many `touched` files, `--full-hash`, or a first backup.
- **Wasted writes**: large files that turned out to be backed up already. A higher `--memory-limit` avoids that for files up to the new limit.
- **Final sync** taking long: the OS was holding a lot of unwritten data. A smaller `--flush-interval` spreads that out over the backup.
- **Before it starts**, adding up the source: `--no-size-check` skips that.

## The dashboard looks wrong or isn't shown

The dashboard is `disk-hog-backup-tui`'s, and is only drawn when both stdout and stderr are terminals; otherwise it prints the plain log. If your terminal doesn't draw it well, run `disk-hog-backup` instead, with the same options. If the terminal is small, the dashboard shows fewer panels; make it taller to see them all.

## Ctrl-C didn't stop it straight away

The first Ctrl-C stops the backup once the file it's on is done, which for a very large file can take a while. Press Ctrl-C again to stop at once. Either way the unfinished set is left as a `wip_` folder.

## The desktop app won't start

`disk-hog-backup-desktop` draws its window with the system's webview. On Linux that's WebKitGTK: if it says a library such as `libwebkit2gtk-4.1.so.0` or `libxdo.so.3` can't be found, install them (on Debian and Ubuntu, `sudo apt-get install libwebkit2gtk-4.1-0 libxdo3`). On Windows it's WebView2, which comes with Windows 10 and 11; if it's missing, install the [WebView2 runtime](https://developer.microsoft.com/microsoft-edge/webview2/). macOS has its own built in. The two commands, `disk-hog-backup` and `disk-hog-backup-tui`, don't need any of them.

The "Back up" button stays greyed out until both folders are full paths (starting with `/` on Linux and macOS, or a drive letter such as `D:\` on Windows), as a relative path would depend on where the app was started from.
