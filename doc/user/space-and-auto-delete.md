# Running out of space and `--auto-delete`

Because unchanged files are shared between backups, each extra backup only takes the space of what changed. Even so, a backup disk fills up eventually. You can delete old backups yourself, or let Disk Hog Backup do it with `--auto-delete`.

## Without `--auto-delete`

If the backup disk fills up, the backup fails with a "no space left" error from the OS, and the half-finished set is left as a `wip_dhb-set-…` folder. Earlier sets aren't affected. Free some space (see [Deleting backups yourself](#deleting-backups-yourself)), delete the `wip_` folder, and run the backup again.

## With `--auto-delete`

```sh
disk-hog-backup --source ~ --destination /media/me/backup-disk/backups --auto-delete
```

Before writing each file that needs new space (not files that are unchanged and only linked), it checks the free space on the backup disk. If there isn't room for the file plus 64 MiB to spare, it deletes an old backup set and checks again, until there's room. Before saving the new set's MD5 list at the end, it does the same for the list.

Each deletion is logged:

```
⚠️ Low space on backup disk (need 1.2 GiB plus 64.0 MiB headroom, have 900.0 MiB), auto-deleting old backup...
🗑️ Deleting backup set: dhb-set-20260314-020000
Deleted backup set dhb-set-20260314-020000
```

and listed in the dashboard's Backup sets panel and the stats file.

### Which backup gets deleted

It never deletes:

- the set being made;
- the most recent complete set;
- `wip_` folders (unfinished backups);
- anything that isn't a backup set.

Among the rest, it picks at random, weighted towards sets that were made soon after the set before them. A set's weight is `(1 / days since the previous set)²`, so:

- of a set made one day after the previous one, and a set made ten days after the previous one, the first is a hundred times more likely to be deleted;
- clusters of backups close together get thinned out first, and what's left stays spread out over time, rather than only the oldest being deleted;
- the very oldest set has no set before it, which counts as an enormous gap, so it's almost never deleted. You keep a backup from the start until it's the only thing left to delete.

The randomness means you can't predict exactly which set goes, but over many deletions you keep backups spread across the whole period the disk covers. See [ADR-004](../adr/0004-automatic-space-management-and-testing-strategy.md) for the reasoning.

### What's deleted with a set

The set's folder, `<set>.md5` and `<set>.md5.md5`. Its `<set>-stats.txt` and `<set>.log` are kept, so you still have a record of the backup, its design report and what it did. Delete old logs yourself if they take too much space: each has a line per file.

Deleting a set only frees the space of files that no other set links to. Deleting an old set whose files are all still in later sets frees almost nothing, so several sets may go before there's room for a large new file.

### When there's nothing left to delete

If only the most recent set is left and there still isn't room, the backup stops with a clear error rather than failing halfway through a file:

```
Backup disk is full: need …, have …, and auto-delete has no backup sets left to delete (the most recent set … is always kept)
```

If the file would fit but without the 64 MiB to spare, it warns and carries on.

The backup disk is too small for the source at that point. Use a bigger disk, or [ignore](ignoring-files.md) more.

### Is it safe?

`--auto-delete` is off unless you ask for it, because it deletes backups without asking. Things to know before turning it on:

- **A file deleted or corrupted in the source disappears from your backups** once every set holding it has been deleted. With auto-delete that can happen without you noticing. Check now and then for files that have gone missing; see [Spotting lost files](verifying-and-restoring.md#spotting-lost-or-corrupted-files).
- **It only counts space on the backup disk.** Other things on the same disk can use up space too, and auto-delete will delete backups to make room for the backup whatever is using the rest.

## Deleting backups yourself

A set can be deleted at any time without breaking the others: every set is complete, and shared files are only freed when the last set holding them is deleted. Delete the folder and **its MD5 files together**:

```sh
cd /media/me/backup-disk/backups
rm -rf dhb-set-20260314-020000 dhb-set-20260314-020000.md5 dhb-set-20260314-020000.md5.md5
```

The stats file can stay or go.

- Leaving a set folder without its `.md5` list makes the next backup fail (see [Troubleshooting](troubleshooting.md#a-set-has-no-md5-list)).
- An `.md5` list left without its folder is harmless; it's ignored.

To see how much space deleting a set would free, list it last after all the others: `du` counts each shared file once, against the first folder it's listed under, so the last figure is only what no other set shares:

```sh
cd /media/me/backup-disk/backups
set=dhb-set-20260314-020000
du -sh $(ls -d dhb-set-*/ | grep -v "^$set/") "$set" | tail -1
```

## How much space will I need?

The first backup needs as much space as the source (minus [ignored](ignoring-files.md) files, and less for sparse files). Each later one needs the space of the files that were new or changed since, plus the MD5 list (a line per file: the hash and the path). So a disk twice the size of the source holds the first backup, plus as much change as the source's size again.
