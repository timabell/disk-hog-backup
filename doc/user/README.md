# Disk Hog Backup user guide

Disk Hog Backup backs up a folder to another disk, usually an external USB hard disk. Every backup is a complete, ordinary folder you can browse and copy back with any file manager. Files that haven't changed since an earlier backup are hardlinked to the copy that's already there, so each extra backup only takes the space of what changed.

> ⚠️ Disk Hog Backup is beta software. Keep other, current backups too, and follow at least the [3-2-1 backup rule](https://en.wikipedia.org/wiki/Backup#3-2-1_Backup_Rule).

## Contents

1. [Getting started](getting-started.md): install, your first backup, what ends up on the backup disk, running it on a schedule
2. [How it works](how-it-works.md): backup sets, hardlinks, how unchanged files are recognised, what is and isn't backed up
3. [Metadata: the trade-off for space](metadata-trade-off.md): why timestamps and permissions in older backups can be newer than the backup itself, and what that means for restores
4. [Ignoring files](ignoring-files.md): `.dhbignore` files and their pattern syntax
5. [Running out of space and `--auto-delete`](space-and-auto-delete.md): how old backups are chosen for deletion, and deleting backups yourself
6. [Verifying and restoring](verifying-and-restoring.md): checking backups with `md5sum`, spotting lost files, getting files back
7. [What you see while it runs](output.md): the live dashboard, the log, and the stats file with its design report
8. [Options reference](options.md): every command-line option
9. [Troubleshooting](troubleshooting.md): error messages and what to do about them

## Design priorities

Where they conflict, Disk Hog Backup chooses in this order:

1. **Your data is recoverable without the tool.** Backups are plain files and folders: no database, no archive format, no encryption. Encrypt the disk instead (for example with LUKS).
2. **Content is right.** Every file that's read is hashed with MD5, the hashes are saved next to each backup, and a file that's read is only linked to an existing copy when the hashes match. A file with the same size and modification time as its copy in the last backup isn't read at all, though (see Speed, below), so a change that puts the modification time back is missed. [Checking the source against a backup](verifying-and-restoring.md#checking-the-source-against-a-backup) shows any such file, and `--full-hash` reads every file.
3. **Space.** Identical content is stored once, however many backups, paths or duplicate files hold it.
4. **Metadata.** Modification times and permissions are kept, but because hardlinked copies share them, an older backup can show the metadata of a later one. See [Metadata: the trade-off for space](metadata-trade-off.md).
5. **Speed.** Unchanged files are recognised by size and modification time without being read ([ADR-008](../adr/0008-trust-size-and-mtime.md)).

## Further reading

- [Architecture decision records](../adr/), for the reasoning behind the design
- [Developer documentation](../dev/development.md), to build, test or change it
