# What you see while it runs

## Before the backup

It starts by printing:

- the version, licence and home page, which also start the [log file](#the-log-file);
- the backup disk's size and free space;
- the existing backup sets it can link to, newest first, or that there are none and everything will be copied;
- with the dashboard, or with `--size-check`, the size of the source, from adding it up first for the percentage and ETA (skipped with `--no-size-check`).

## The live dashboard

In a terminal (stdout and stderr both terminals), or with `--tui`, it shows a dashboard that's redrawn in place. Nothing is printed above it while it runs: the last few lines of the log, files and warnings included, are in its Log panel, and the [log file](#the-log-file) has them all:

```
 dhb-set-20261228-091500 → /media/me/backup-disk/backups ███████████░░░░░░░░░  54.2%  ETA 00:12:40
 384.0 GiB of 708.4 GiB   181,204 of ~330,000 files   elapsed 00:14:58   now 94 MB/s, run 470 MB/s
 ─ Outcomes ──────────────────────────────────── ─ Backup disk ─────────────────────────────────
 unchanged            178,950   370.8 GiB  linked │ free 1.1 TiB   written this run 12.9 GiB
 new content            2,104    12.8 GiB  copied │ unwritten in memory 1.8 GiB (OS, all disks)
 touched                  148   380.2 MiB  linked │
 moved or reverted          2   190.7 MiB  linked │ writing dhb-set-20261228-091500
 duplicate                  0         0 B  linked │ sets 23 (2025-03-01 … 2026-12-21)
 wasted writes                   190.7 MiB        │ deleted this run: none
 skipped            9 ignored, 3 inaccessible     │
 warnings                   0                     │
 ─ Time (now / run) ─────────────── ─ Calls (now) ──────────────── ─ Rates (now / max) ─────────
 backup disk metadata  71% /  64%  │ src meta    2,310/s  4.3 µs  │ read      96 / 520 MB/s
 backup disk writes    18% /  22%  │ dst meta      310/s  2.29 ms │ hash      96 / 1100 MB/s
 hashing                6% /   8%  │                              │ write     94 / 138 MB/s
 source reads           5% /   6%  │                              │
 verdict (now): mostly backup disk metadata (71% of the time); a hasher thread could save at most …
 settings: full hash off, auto-delete on, size check on, memory limit 64.0 MiB, flush interval 256.0 MiB
 ─ Log ─────────────────────────────────────────────────────────────────────────────────────────
  unchanged linked    3.9 MiB    300 µs  Pictures/2026/12/IMG_4410.jpg
  moved     linked  202.2 MiB  412.0 ms  Videos/clip.mp4 (same content as dhb-set-…/old-name/clip.mp4)
  new       copied   18.0 KiB    1.1 ms  Documents/notes/2026-12-28.md
            …         1.7 GiB     (62%)  Videos/2026/holiday.mp4
```

(The figures are made up.) "Now" figures are over the last few seconds (`--dashboard-window`, 5 by default); "run" figures are since the start.

| Panel | Shows |
|---|---|
| Progress (top two lines) | the set being written and where; bytes and files done of the total, elapsed time, ETA, and the rate now and over the run |
| Outcomes | files and bytes by what happened to them (see [How it works](how-it-works.md#backing-up-each-file)); bytes written and then replaced by a link ("wasted"); copies made because a file couldn't take another link; paths skipped and why; how many warnings there have been (problems it carried on past, such as a file it couldn't read), in bold if any. Each warning is in the Log panel as it happens and repeated after the summary |
| Backup disk | free space, bytes written by this run, and on Linux how much data the OS is still holding in memory for the disks. While that grows, the write rate is the rate into memory, not to the disk |
| Backup sets | the set being written, how many sets there are with the oldest and newest, and any deleted by `--auto-delete` in this run |
| Time | where the time is going, as a share of the time, now and over the run. The categories are the same as the [design report](#the-design-report)'s |
| Calls | metadata lookups per second on each disk, and how long each takes. Microseconds mean the OS's cache is answering; milliseconds mean the disk is, and a hard disk is seeking |
| Rates | read, hash and write speeds while doing each, now and the highest seen |
| Verdict | what's limiting the speed right now |
| Settings | the options in effect |
| Log | the last few lines of the log, newest at the bottom: files as in the [plain log](#the-plain-log), skipped paths, warnings (in bold) and the rest; then the file being backed up, with how far through it is if it's large |

If the terminal isn't tall enough for everything, only the Progress and Log panels are shown, or just Progress. It only displays: there are no keys to press. Ctrl-C stops the backup at once. When the backup finishes, the final dashboard is left on screen above the summary.

## The plain log

Without a terminal, for example from cron or with the output redirected to a file, or with `--no-tui`, it prints just the log, one line per file, as it happens. There's no progress line, and it doesn't add up the source first unless you add `--size-check`:

```
  unchanged linked    3.9 MiB    300 µs  Pictures/2026/12/IMG_4410.jpg (from dhb-set-20261227-091500)
  touched   linked    1.2 KiB    150 µs  notes.txt (from dhb-set-20261227-091500)
  moved     linked  202.2 MiB  412.0 ms  Videos/clip.mp4 (same content as dhb-set-20261227-091500/old-name/clip.mp4)
  duplicate linked    3.9 MiB    1.2 ms  Pictures/copy of IMG_4410.jpg (same content as Pictures/2026/12/IMG_4410.jpg in this backup)
  changed   copied   18.0 KiB    1.1 ms  Documents/todo.md (changed since dhb-set-20261227-091500)
  new       copied   18.0 KiB    1.1 ms  Documents/notes/2026-12-28.md
```

The columns are: what had happened to the file, what was done, its size, how long it took, and its path in the source, with a note on where a link came from or why a copy was made.

| First column | Meaning |
|---|---|
| `unchanged` | same size and modification time as the copy in an earlier set; linked without being read |
| `touched` | new modification time, same content as before; linked |
| `moved` | same content as a file at another path in an earlier set (moved, renamed or copied); linked |
| `reverted` | same content as an older version at the same path; linked |
| `duplicate` | same content as a file already backed up in this run; linked |
| `changed` | new content at a path that was backed up before; copied |
| `new` | content and path not seen before; copied |

A file is copied rather than linked, with a note saying why, when the existing copy has too many hardlinks, or when linking would change the modification time or permissions of another file that shares the copy (see [Metadata](metadata-trade-off.md#when-it-doesnt-happen)).

Other lines say what was skipped (`Ignoring: …`, `Skipping special file: …`) and what auto-delete did. Lines starting `Warning:` are for things that went wrong without stopping the backup, such as a file that couldn't be read, and are all listed again at the end.

The copy never waits for the terminal except when the output can't keep up at all, so a slow terminal doesn't slow the backup down much, and no line is ever dropped.

## At the end

- `MD5 hashes saved to: …` and `MD5 checksum saved to: …`: the set's MD5 list and its checksum.
- `Flushing writes to the backup disk...`: waiting for everything to be on the disk before the set is marked complete. On a slow disk this can take a while.
- The summary, also saved as `<set>-stats.txt` (below).
- `Warnings (N):` with every warning from the run, if there were any.
- `Log saved to: …`: where the [log file](#the-log-file) is.

If the backup fails, the warnings from before it failed are listed, followed by `Backup failed: …` with the reason and where the log is.

## The log file

`<set>.log`, beside each set, has every line of the [plain log](#the-plain-log), whether or not the dashboard was shown, then the summary and the warnings. While the backup runs it's `wip_<set>.log`, and it's renamed with the set. If the backup fails, it ends with the warnings and `Backup failed: …`, and keeps its `wip_` name beside the unfinished set.

It has a line for every file, so on a large source it can be hundreds of MB. `--auto-delete` keeps it when it deletes its set, like the stats file.

## The stats file

`<set>-stats.txt`, beside each set, records the run. It's kept even if `--auto-delete` later deletes the set. It has:

- **Time:** when it started and finished, and how long the size check and the whole run took.
- **Backup Set Stats:** files and bytes hardlinked from the same path, hardlinked by content from elsewhere, and copied.
- **Disk Space:** used and free before and after, how much the backup used, and the size of the MD5 list.
- **Backup Disk:** device, mount point, filesystem, UUID and label, to tell which disk it was.
- **Existing Backup Sets on Disk**, and any deleted.
- **The design report** (below).

### The design report

The last section, also printed at the end of each run, says where the run's time went and what's limiting the speed. It holds no file paths and no host name.

- **Environment:** OS, CPU, memory, and how each disk is put together (filesystem, encryption, LVM, RAID, USB, rotational or not).
- **Settings:** the options in effect.
- **Workload:** files and bytes by what happened to them, as in the log, and how many were hashed in memory or streamed.
- **Time:** the run's time by category: source metadata, source reads, hashing, backup disk metadata, backup disk writes, wasted writes, the final sync, auto-delete, and other. Together they add up to the run's time.
- **Calls:** how many calls each category made, and the average time of each.
- **Rates:** read, hash and write speeds while doing each.
- **Waste:** bytes written and then replaced by a link.
- **Verdict:** the largest category, and how much running some of the work in parallel could save at most.

Reports from different machines and disks are how the tool gets tuned. If yours is unusual (anything other than an SSD backing up to a USB hard disk especially), please consider sharing it in [an issue](https://github.com/timabell/disk-hog-backup/issues).
