# How it works

## Backup sets

Each run makes a new **backup set**: a folder called `dhb-set-YYYYMMDD-HHMMSS` (the start time, in UTC) in the destination, holding a complete copy of the source. Sets are dated by their names, so don't rename them: a `dhb-set-` folder whose name isn't a date [stops the next backup](troubleshooting.md#a-set-folders-name-isnt-a-date). There's no "full" or "incremental" backup to keep track of: every set is complete, and any set can be copied back on its own.

Sets share storage through **hardlinks**. A hardlink is a second name for the same data on disk: if `report.pdf` is the same in today's set as yesterday's, today's set has a hardlink to yesterday's copy rather than a second copy. Deleting either set leaves the other intact; the data is only freed when the last name for it is deleted. So you can delete any set, old or new, without breaking the others.

The backup disk needs a filesystem with hardlinks, such as ext4, btrfs or XFS on Linux, NTFS on Windows, or APFS on macOS. FAT and exFAT, which many USB disks come formatted with, don't have them.

## Backing up each file

For each file in the source, in this order:

1. **Unchanged?** If an earlier set has a copy at the same path with the same size and modification time, the file is linked to it without being read. That's what makes later backups fast. Trusting the modification time is a deliberate choice, explained in [ADR-008](../adr/0008-trust-size-and-mtime.md); `--full-hash` turns it off, and [checking the source against a backup](verifying-and-restoring.md#checking-the-source-against-a-backup) finds any file it missed.
2. **Otherwise the file is read and hashed** (MD5).
3. **Is the content already backed up?** The hash is looked up in every earlier set's MD5 list, and among files already backed up in this run. If it's found, the file is linked to that copy. This catches:
   - a file that was **touched**: saved again unchanged, or given a new modification time;
   - a file that was **moved** or renamed, or copied to a new place;
   - a file **reverted** to an older version that's still in an older set;
   - a **duplicate**: the same content as another file in this backup.
4. **Otherwise it's copied**: a **new** file, or one that **changed**.

The log line for each file says which of these happened. See [What you see while it runs](output.md#the-plain-log).

### Small and large files

Files up to `--memory-limit` (64 MiB by default) are read into memory and hashed before anything is written, so if their content is already backed up they're linked without writing a byte.

Larger files are hashed while they're written, to avoid reading them twice. If the content turns out to be backed up already (a large file moved, renamed or touched), the new copy is replaced by a link to the existing one afterwards. That write was wasted: the stats file counts it under "Waste". While it happens, the backup disk needs room for the extra copy.

### Hardlink limits

Filesystems limit how many names one file can have (65,000 on ext4). Identical small files, empty files especially, can hit that after many backups. When a copy can't take another link, the file is copied instead, and the log says why.

### Sparse files

Files with large runs of zeros, such as virtual machine disk images, are written with holes where the data is all zeros, so they take no more space in the backup than in the source. See [ADR-005](../adr/0005-sparse-file-preservation.md).

## What is and isn't backed up

| In the source | In the backup |
|---|---|
| Regular files, including hidden ones | Copied or linked, with their modification time, access time and (on Linux and macOS) permissions. See [Metadata](metadata-trade-off.md) for how hardlinking affects these |
| Folders, including empty ones | Recreated |
| Symbolic links | Recreated as symbolic links with the same target. They aren't followed, so the target isn't backed up through the link |
| Named pipes, sockets and device files | Skipped, and listed as skipped |
| Paths matched by a [`.dhbignore`](ignoring-files.md) | Skipped, and listed at the end |
| Files or folders you don't have permission to read | Skipped with a warning, listed again at the end. The backup carries on |
| Files deleted while the backup is running | Skipped with a warning, listed again at the end |

Not kept:

- **Owner and group.** Files in the backup belong to whoever ran the backup. Run it as the user whose files they are.
- **Extended attributes and ACLs.**
- **Folder timestamps and permissions.** Folders get the backup's own.
- **Hardlinks within the source** as such. Each path is backed up; since hardlinked paths have the same content and metadata, they end up linked together in the backup anyway.

### Files that change during a backup

Each file is copied as it is when it's read. There's no snapshot of the whole source, so a backup that runs while files are changing can catch related files at different moments (a database and its journal, say). For a consistent copy of something that's always changing, stop it first, or back up a filesystem snapshot (LVM, btrfs, ZFS) instead of the live folder.

## The MD5 lists

Next to each set, `<set>.md5` lists the MD5 of every file in the set, in the format `md5sum` reads, with paths relative to the set folder. `<set>.md5.md5` holds the MD5 of that list. They're used:

- by you, to [check the backup](verifying-and-restoring.md) and to spot files that have gone missing from the source;
- by later backups, to find content that's already backed up anywhere on the disk without reading the earlier sets.

Every set must have its MD5 list: if one is missing, the backup stops before it starts rather than quietly making a backup that can't link to that set (see [Troubleshooting](troubleshooting.md#a-set-has-no-md5-list)).

## Interrupted backups

While a backup runs, its set is called `wip_dhb-set-…`. Only when everything has been copied, the MD5 list saved and the data flushed to the disk is it renamed to `dhb-set-…`. So:

- a set without `wip_` is always complete, even if the disk was unplugged or the machine lost power just after;
- a `wip_` folder is a backup that didn't finish. Later backups don't link to it, and `--auto-delete` doesn't delete it. Its `wip_….log` beside it says how far it got and, unless it was killed or stopped with Ctrl-C, why it failed. Delete both yourself once you've checked you don't need anything in the folder.

The "Flushing writes to the backup disk..." step at the end is that flush: it can take a while on a slow disk, because the OS may still be holding data it said it had written.

## Speed

Most of a later backup's time goes on looking up files on both disks, not copying, because most files are unchanged. To see where a run's time went, read the [design report](output.md#the-design-report) at the end of the stats file. The options that affect speed are `--memory-limit`, `--flush-interval`, `--full-hash` and `--no-size-check`; see the [options reference](options.md).
