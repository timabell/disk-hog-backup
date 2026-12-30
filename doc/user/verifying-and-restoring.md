# Verifying and restoring

## Checking a backup

Every set has an MD5 list beside it, readable by the standard `md5sum` tool. To check a set:

1. Check the list itself hasn't been corrupted:

   ```sh
   cd /media/me/backup-disk/backups
   md5sum -c dhb-set-20261228-091500.md5.md5
   # dhb-set-20261228-091500.md5: OK
   ```

2. Check every file in the set against it. The paths in the list are relative to the set folder, so run it from inside the set:

   ```sh
   cd dhb-set-20261228-091500
   md5sum -c ../dhb-set-20261228-091500.md5
   ```

   Each file is listed as `OK` or `FAILED`. To see only problems, add `--quiet`.

This reads every byte of the set, so it takes as long as reading the whole backup. It's worth doing now and then: disks degrade, and a backup you can't read is no backup. Because sets share files, checking the newest set checks most of the data the older ones hold too.

A file that fails holds different data from when it was backed up: the backup disk is damaged, or something changed the file in the backup. Copy what you need off the disk and replace it.

## Checking the source against a backup

The same list can check the source. A file whose size and modification time match its last backup is linked without being read, so if something changed a file and put its modification time back, the backup still holds the old content. Run `md5sum -c` from the folder you back up, against the newest set's list:

```sh
cd ~/Documents   # the folder you back up
md5sum -c --quiet /media/me/backup-disk/backups/dhb-set-20261228-091500.md5
```

Any file listed as `FAILED` differs from the backup: changed since it was made, changed without its modification time changing, or corrupted on the source disk. Files deleted since are listed too. If one shouldn't have changed, back up again with `--full-hash`, which reads every file.

## Spotting lost or corrupted files

A backup only helps if you notice in time that you need it. If a file is deleted by accident, or corrupted on the source disk (bit rot), the next backup faithfully backs up its absence or the damage. With [`--auto-delete`](space-and-auto-delete.md), the last good copy can then be deleted before you notice.

The MD5 lists make this checkable. Comparing the newest set's list with an earlier one shows every piece of content that was in the earlier backup but isn't anywhere in the newest one: files deleted, or changed (including by corruption). For example, content in the previous set that's no longer in the newest:

```sh
cd /media/me/backup-disk/backups
join -v1 <(sort dhb-set-20261227-091500.md5) <(sort dhb-set-20261228-091500.md5) | sort -k2
```

`join` compares the hashes, so a file that was only renamed or moved doesn't show up; one whose content changed does. The [awol-hashes.sh](https://gist.github.com/timabell/f7f776c7f0792ea13ef44798082b9935) script does the same more thoroughly: with [md5-tools](https://github.com/timabell/md5-tools) and [paths2html](https://github.com/timabell/paths2html), gives a collapsible list of every file whose content has gone from the latest backup. Reviewing that after a backup quickly shows any loss you didn't intend, and where things have changed.

## Restoring

There's nothing special to restore: a backup set is an ordinary folder. Browse it in a file manager and copy back what you need, or from a terminal:

```sh
# One file
cp -a /media/me/backup-disk/backups/dhb-set-20261228-091500/Documents/report.odt ~/Documents/

# A whole folder, keeping times and permissions
rsync -a /media/me/backup-disk/backups/dhb-set-20261228-091500/Documents/ ~/Documents/
```

Tips:

- **Pick the set by its name**, which is when it was made (UTC). Don't go by the modification times of files in an old set: they can be later than the set, because hardlinked copies share metadata. See [Metadata: the trade-off for space](metadata-trade-off.md).
- **To find which set has the version you want**, search the MD5 lists: `grep 'Documents/report.odt' *.md5` shows each set's hash for that file, and where the hash changes is where the file changed.
- **Check permissions** on anything where they matter (scripts, SSH keys): files restored from an older set may have the permissions of a later backup, and owner and group aren't kept.
- **Copying a set to another disk:** use `rsync -aH` (the `-H` keeps hardlinks) to copy several sets without each taking full size. A single set copies fine without it.
- **Restoring to a different machine** works the same: the files don't depend on Disk Hog Backup.

## Moving the backups to a new disk

To keep the shared storage, copy the whole destination with hardlinks preserved:

```sh
rsync -aH /media/me/old-disk/backups/ /media/me/new-disk/backups/
```

Copy the `.md5` and stats files too (the command above does). Without `-H` every set would take its full size.
