# Metadata: the trade-off for space

**Short version:** the content of every file in every backup set is exactly as it was when that set was made. The *modification time and permissions* shown for a file in an older set can be those of a later backup, because hardlinked copies share them. Disk Hog Backup chooses this deliberately: it saves space and keeps content right, at the cost of exact historical metadata.

## Why it happens

A hardlink is a second name for the same data on the disk. The data and the file's metadata (modification time, access time, permissions, owner) belong to the data, not to the name. So every set that links to one copy sees the same metadata, and changing it through one set changes it in all of them.

Disk Hog Backup links a file to an existing copy when it's unchanged (the same size and modification time as its copy in the last backup), or when it's read and its hash matches. Suppose `notes.txt` was backed up on Monday, and on Tuesday you open and save it without changing anything. It now has a new modification time, but the same content. Tuesday's backup:

1. sees the modification time differs, so reads and hashes the file;
2. finds the same content in Monday's set, so links to Monday's copy instead of storing a second one;
3. sets the shared copy's modification time to Tuesday's, so that Tuesday's set matches the source.

Monday's set now also shows Tuesday's modification time for `notes.txt`. Its content is still exactly what it was on Monday, which is also exactly what it was on Tuesday.

The same goes for:

- **permissions**: `chmod` a file, and the next backup links to the existing copy and changes its permissions, in every set that shares it;
- **moved or renamed files**: the old copy is linked into the new set at the new path, and given the file's current metadata;
- **reverted files**: content restored to what an older set holds is linked to that older copy, and the copy given the current metadata.

## When it doesn't happen

The shared copy's metadata is only changed if nothing else still in use depends on it:

- **Duplicates in the source.** If two files have the same content but different modification times or permissions (say `photo.jpg` and a `photo copy.jpg` made later), they're not linked together. Each gets its own copy. Otherwise setting one's metadata would change the other's, the next backup would see the other as changed and set it back, and so on with every backup.
- **A copy of a file that's still in the source.** If content found at another path belongs to a file that still exists, it's only linked if the metadata already matches.
- **Two files that shared a copy, then one changed.** If identical files were linked together and one is later touched, the touched one gets its own copy, so the two don't keep swapping metadata.

These cases cost space (a second copy of the same content), but keep each file's metadata right in the newest set, and stop later backups seeing changes that aren't there.

## What it means for you

- **The newest set's metadata is right.** Every file in the newest backup has the modification time and permissions the source had when it was made (except owner, group, extended attributes and folder metadata, which [aren't kept](how-it-works.md#what-is-and-isnt-backed-up) at all).
- **An older set's content is right, but its metadata may be newer.** Don't use modification times in an old set to tell when a file last changed as of that backup. Use the set's name for when it was made, and compare MD5 lists between sets to see which files changed.
- **Restoring from an older set** gives you the right content, possibly with a later modification time or later permissions. If a restored file's permissions matter (scripts, keys), check them.
- **Verifying** with `md5sum -c` isn't affected: it only checks content.

## Why this choice

Other tools choose differently. `rsync --link-dest`, for example, only links a file to an earlier copy if "the files must be identical in all preserved attributes (e.g. permissions, possibly ownership)" ([rsync(1)](https://man7.org/linux/man-pages/man1/rsync.1.html)), and otherwise makes a new copy. That keeps every set's metadata exactly as it was, but a file that was only touched, re-saved or `chmod`ed takes its full size again in every backup after the change. Re-saving a folder of photos, or a tool that touches files it doesn't change, can double a backup's size.

Disk Hog Backup is for keeping as many backups as possible on one disk. It treats the content as what matters, and the space to keep more versions of it as worth more than exact metadata in older versions. In order: content first, then space, then metadata (see the [design priorities](README.md#design-priorities)).

If you need exact historical metadata in every backup, use a tool that copies on any metadata change, and plan for the space.
