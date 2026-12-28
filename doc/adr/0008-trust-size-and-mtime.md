# ADR-008: Trust Size and Modification Time for Unchanged Files

**Date:** 2025-10-07 (decided and implemented); written up 2026-12-28

## Status

Accepted, recorded after the fact. Implemented in 49a7686 ("Implement timestamp trust optimization for faster backups") for [#58](https://github.com/timabell/disk-hog-backup/issues/58), with an opt-out added in 82f4e63 for [#85](https://github.com/timabell/disk-hog-backup/issues/85). [ADR-006](0006-copy-pipeline-design.md) keeps this decision as the first step of each file's flow ("Unchanged").

This ADR records the discussion on #58, so the reasoning survives if the issue tracker doesn't.

## Context

Before #58, every backup read and hashed every source file in full, and then hardlinked it to the previous set if the MD5 matched. That is correct but slow: a run over a large, mostly unchanged tree reads the whole source disk every time, when almost none of it has changed.

The alternative is the one rsync uses by default: "Rsync finds files that need to be transferred using a 'quick check' algorithm (by default) that looks for files that have changed in size or in last-modified time" ([rsync(1)](https://man7.org/linux/man-pages/man1/rsync.1.html)). rsync offers `--checksum` for when that isn't trusted, warning that with it "both sides will expend a lot of disk I/O reading all the data in the files".

On the issue, luxagen pointed to [RotKraken](https://github.com/luxagen/RotKraken), which also relies on modification times to detect changes: "the gains are way too big to ignore", with no significant problems in practice from tools that do "clever" things with them, and suggested a mode that turns the shortcut off.

### What disk-hog cares about

disk-hog backs up to an external HDD. The failure that matters is: **a file on the local disk has new data, and the backup doesn't get it.** Separating the cases:

| Case | Handled by | Risk |
|---|---|---|
| Content changed, mtime changed | the mtime differs, so the file is read and hashed | none |
| Content the same, mtime changed (touched, re-saved unchanged) | the file is read and hashed; the MD5 matches, so it's linked, not copied | none, just the cost of a read |
| Bit rot on the source or backup disk | separate tooling that watches for known hashes going missing over months; out of scope here | none for this decision |
| **Content changed, size and mtime the same** | nothing, if the shortcut is trusted | **the stale copy is linked into the new set** |

So trusting size and mtime only adds risk in the last row. The question is how that row can happen.

### Requiring an identical mtime

The shortcut requires the mtime to be **identical** to the backed-up copy's, not "no newer than". Clock skew, the system clock moving backwards, can't make a changed file look unchanged: the new mtime would have to land on exactly the old value.

### How content can change with size and mtime unchanged

The discussion on #58 (with an AI assistant, [shared transcript](https://chatgpt.com/share/68e4524d-fd28-8006-bf95-80f492f23771)) narrowed the cases to:

1. **A program sets the mtime after writing.** For example, extracting an archive over an existing file: tar restores the archived mtime unless told not to (`-m, --touch`: "Don't extract file modified time", [tar(1)](https://man7.org/linux/man-pages/man1/tar.1.html)). The same goes for `cp --preserve=timestamps`, `rsync -t`/`-a`, or a script calling `touch -d` or `utimensat()`.
2. **Coarse timestamps.** Filesystems that store times only to a second or two (FAT keeps 2 seconds; exFAT and network shares vary). Two edits within one tick that keep the same size leave the mtime unchanged.
3. **An editor or library that copies the old file's metadata onto the new one** when it saves via a temporary file and rename.
4. **Deliberate backdating** by a user or script.

When challenged for evidence on "some editors", the assistant named Emacs, Qt's `QSaveFile` and old vi variants, but gave no sources that showed it. When this ADR was written, [Qt's `QSaveFile` docs](https://doc.qt.io/qt-6/qsavefile.html) said nothing about keeping the modification time, and the assistant's claim that `tar --touch` *keeps* old mtimes is the opposite of what the option does. No mainstream editor (VS Code, vim, nano, Sublime) was found to restore the old mtime on save. **Case 3 is unconfirmed.**

The key point from the discussion: in nearly all of these cases, preserving the mtime is a deliberate statement that the file should look like an earlier version of itself: restoring from an archive, syncing from another copy, a reproducible build. Data the user wrote by hand, with an edit they'd care about losing, gets a new mtime. What's left:

- tools that change content and reset the mtime on their own (rare outside build systems, whose output isn't primary data);
- coarse-timestamp filesystems, where a quick second edit of the same size can be missed;
- someone backdating files on purpose.

For a personal or workstation backup the practical risk of missing user data is very low.

## Decision

- If a file's **size and mtime are identical** to its newest earlier copy at the same path, it's **hardlinked without being read**.
  - The comparison is with the backed-up copy's own metadata, which is kept in step with the source when linking.
  - On Unix, seconds and nanoseconds must both match. On Windows the comparison uses `last_write_time` (100 ns units).
  - If the newest copy at that path doesn't match, older sets are tried, in case the file was reverted.
- Otherwise it's read and hashed, and linked only if the MD5 matches.
- **`--full-hash`** (#85, added 2026-12-27) turns the shortcut off: every file is read and hashed, for anyone who doesn't trust mtimes on their source.

## Alternatives considered

- **Always read and hash** (the behaviour before #58). Correct in every case above, but reads the whole source on every run, which is most of the run time on a mostly unchanged tree. Kept as `--full-hash`.
- **"Newer than" rather than identical mtime.** Ruled out: clock skew could then hide changes.
- **Also compare inode and ctime**, as the assistant suggested. ctime can't be set directly on Unix, so a restored mtime would show up as a changed ctime. Not done:
  - the backup copy's ctime and inode belong to the backup disk, not the source, so there's nothing to compare against unless they're stored separately;
  - the simple storage constraint (a backup is plain folders plus MD5 lists) rules out an index of extra per-file metadata, as ADR-006 also found;
  - `git checkout`, restores and moves change the inode or ctime without changing content, and would cost a full read each.
- **Distrust mtimes on coarse-timestamp filesystems** (FAT, exFAT, network shares), always hashing there. Not done; `--full-hash` covers it for a user who backs up such a source.
- **Periodic full verification** (re-hash everything every N runs, or a random sample). Not done; it can be done by running with `--full-hash` occasionally. Bit rot is already covered by separate tooling.

## Consequences

- Unchanged files cost a metadata lookup on each disk and a hardlink, not a full read. This is the main reason backups of large, mostly unchanged trees are fast. ADR-006 step 2 then cut the metadata calls themselves.
- A file whose content changed but whose size and mtime were made identical to its last backup is **silently not backed up**: the old copy is linked into the new set. `--full-hash` is the remedy, documented in the README. `test_full_hash_detects_change_hidden_by_restored_mtime` covers both behaviours.
- Because unchanged files are never read, their content is not re-verified on each run. That's acceptable given separate bit-rot tooling.
- Hardlinked copies share one mtime. Since the shortcut compares against the backed-up copy's mtime, linking a file must keep that mtime equal to the source's; otherwise it would look changed on every later run. That's why linking updates the shared inode's metadata (47ab000), and why copies that can't share metadata aren't linked together (7b435a8, 619e5e5).
