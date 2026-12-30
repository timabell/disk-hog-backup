# ADR-006: Copy Pipeline Design: When to Hash, How Many Threads, What to Measure

**Date:** 2026-12-27

## Status

Accepted. Supersedes [ADR-001](0001-streaming-copy-and-md5.md), and [ADR-002](0002-performance-benchmarking-strategy.md)'s pipeline telemetry, with counters that cover the whole run.

## Context

[ADR-001](0001-streaming-copy-and-md5.md) chose a per-file pipeline of reader, hasher and writer threads that writes while it hashes, and cancels the write if the content turns out to exist already.

This ADR is based on reading the code as of main at 5425239, plus timings and `strace` counts from a high-end development machine backing up to a local SSD. The only real setup available to test on is an SSD backing up to a USB hard disk. The tool is meant to work well for anyone, though, so most of this ADR is reasoning rather than measurement. It lays out the problem and the choices as a cost model, so the reasoning can be checked, and says which numbers are cited, measured or assumed.

### How the current pipeline works

For each file, the main thread:

1. stats the source and, if auto-delete is on and the file isn't unchanged, checks free space (`statvfs`)
2. stats every existing version of the path on the backup disk (`get_matching_existing_file`)
3. if size and mtime match (and `--full-hash` isn't set): stats the backup copy again, hardlinks, stats the new link, and maybe chmods or utimes it. Done.
4. otherwise spawns reader, hasher and writer threads. The reader feeds both through channels bounded to 32 chunks (8MB), and the writer starts writing to the destination at once.
5. joins all three. If the hash matches the version at the same path, it sets the cancel flag (too late for anything but the last 8MB), deletes the written file and hardlinks.
6. if the content didn't match the same path, looks the hash up across all sets. If it's found (a moved, renamed or reverted file), it **deletes the file it just wrote** and hardlinks.

Only one file is ever in flight, because the main thread joins every thread before starting the next file.

### Problems found

#### 1. Destination writes wasted when the content already exists

| Case | What happens now | Destination writes that weren't needed |
|---|---|---|
| Moved or renamed file (e.g. a reorganised photo folder) | Full copy written, then deleted, then hardlinked | 100% of the file |
| Same content, new mtime (touched, re-saved unchanged, `git checkout`) | Written while hashing; cancel only saves the last 8MB | file size − 8MB |
| Reverted file (content matches an older set) | Full copy, delete, hardlink | 100% |

From the code: the reader can only get 8MB ahead of the writer, so hashing finishes at about the same time as writing, and the cancel only helps files up to about 8MB. [#64](https://github.com/timabell/disk-hog-backup/issues/64) suspected this ("we might end up writing most of the file before finding out"), and the code confirms it.

What the waste costs depends on the target: bandwidth and seeks on a hard disk, write wear on flash, bandwidth on a network share. It's likely to cost more than reading the source a second time, but that hasn't been measured.

#### 2. Repeated metadata calls on the backup disk

`strace -c` of an incremental run over 20,000 unchanged files counted **about 13 `statx` calls per file**. Several of them are on the backup disk: each version of the path, the copy again, then the new link. On top of those come `linkat` and sometimes `utimensat` or `fchmodat`. On a hard disk with a cold cache, each of these can be a seek of several milliseconds; on a network share, a round trip. In an incremental run nearly every file is unchanged, so these calls may be much of the run time on a hard disk. That hasn't been measured.

Most of these calls are repeats; see Unchanged files, below.

#### 3. The pipeline stats can't find the bottleneck

`format_pipeline_stats` and `format_bottleneck_analysis` have the right idea, but:

- **They only cover streamed copies.** Time on the directory walk, source and backup-disk stats, hardlinking, chmod and utime, hash lookups, auto-delete, log output, writing the MD5 list and the final sync isn't counted. The bottleneck verdict is worked out from the streamed copies alone, so an incremental run that copies a few files and spends most of its time on backup-disk metadata gets a verdict about those few copies (one of its outcomes is "Pipeline appears well-tuned"), and a run that copies nothing gets no pipeline stats at all.
- **The percentages are of the summed thread time, not of wall-clock time.** "Writer busy 50%" doesn't say whether the writer was busy for half the run.
- **The thresholds are fixed against the 32-chunk queue**, and are tied to this pipeline's design.
- **The suggested fixes can't be applied.** "Increase GLOBAL_MAX_BUFFER" refers to a constant, and the memory throttle it relates to never triggers (see 5). "Consider faster disk" isn't actionable.
- **Wasted work isn't counted:** bytes written and then discarded on a hash match, or bytes read twice.

#### 4. Dirty page buffering hides the destination's real speed

`syncfs` before and after the rename to a complete set is now on main (91c3e77), so a set marked complete is on disk. But the OS lets unwritten data build up in memory, up to a limit set as a share of available memory on Linux ([`dirty_ratio`](https://docs.kernel.org/admin-guide/sysctl/vm.html)). Until that limit is reached, `write()` returns without waiting for the disk, so the progress rate and ETA can be too optimistic, and the time shows up in the final sync instead. The same goes for the stats: the measured write time can be the time to copy into memory, not to the disk. See Flushing.

#### 5. Smaller issues

- **Per-file overhead is small.** Backing up 20,000 × 4KB files to a local SSD took 1.71s, against 0.28s for `cp -a` (measured on the development machine): about 70µs extra per file, of which spawning three threads is part. That's small next to a hard disk seek (~17ms in the illustrative costs below).
- **The global memory limit never triggers.** `GLOBAL_MEMORY_USAGE` and its 10ms sleep loop are unused, because with one file in flight the real limit is `MAX_QUEUE_CHUNKS × CHUNK_SIZE` = 8MB. ADR-001 and `threading.md` describe concurrency that doesn't exist.
- **Every byte is copied twice after the read.** `chunk_to_write_ops` copies every data region into a new `Vec` (`chunk[..].to_vec()`).
- **Terminal output is unbuffered.** Each file gets two log lines plus a progress redraw, about 21 unbuffered `write` calls per file. While the tool is in active development, every file is still logged; buffering the output and redrawing progress on a timer cuts the calls without losing any of it.

## Goals and constraints

The project's aim is to fill and maintain a backup disk automatically and as efficiently as possible, with backups that are normal folders of hardlinked files plus `md5sum` hashes. For the copy pipeline, that means:

1. **Works well on the hardware people actually have**, not just the development machine.
2. **Simple storage.** Plain folders, hardlinks and standard `md5sum` files only. No custom index, so anything the tool needs to know must come from those files or from the filesystem. This is a hard constraint: it rules some options out.
3. **An obvious bottleneck.** The final stats show where the time went, so a user with different hardware can see what's slow and report it.
4. **Keep it simple.** No more machinery than the hardware needs.

## Problem space

Two things decide what a backup run costs: the environment it runs in, and what has happened to the files since the last backup.

### Environment

| Dimension | Range | What it makes expensive |
|---|---|---|
| Source disk | NVMe or SATA SSD, hard disk, network | SSD: little. Hard disk: seeks, so per-file metadata calls and re-reads of large files |
| Backup disk | USB hard disk, USB SSD, network share | Hard disk: writes and seeks. USB SSD: writes, less so. Network: a round trip per call |
| CPU | fast desktop to cheap laptop | slow CPU: hashing |
| Backup disk storage stack | a filesystem (ext4, btrfs; later NTFS or APFS), often on an encryption layer such as LUKS | encryption: CPU work for every byte written or read, which matters on a slow CPU. Filesystem: where metadata lives on the disk, so how much the disk seeks between areas (see Backup disk order) |
| Free memory | a few GB to tens of GB | little memory: holding files in memory, and keeping recently read files cached |
| Operating system | Linux, later macOS and Windows | Windows: opening files (see Concurrency, below) |

Four combinations are used to test the reasoning. Only the first is available to test on, and none of the options below has been measured on any of them yet.

| Setup | Likely limit |
|---|---|
| *SSD to USB HDD*: the main use case. The maintainer's backup disks are ext4 on LUKS, with btrfs on LUKS on at least one and likely more later | backup disk writes and seeks |
| *HDD to USB HDD*: an older PC, or a data disk | seeks on both disks |
| *Slow-CPU laptop*: SSD to USB SSD on a cheap laptop | hashing |
| *Network share*: anything to a network share | a round trip per call. Not a target for now, but the choices shouldn't rule it out |

### Workload: what has happened to each file

| File case | How it's recognised | The least work possible |
|---|---|---|
| Unchanged | same path in the most recent set has the same size and mtime | one metadata call on each disk, and a link |
| New | hash not found anywhere | read, hash, write |
| Touched (same content, new mtime) | hash matches the same path in an earlier set | read, hash, link |
| Moved or renamed | hash matches a different path | read, hash, link |
| Reverted | hash matches an older version | read, hash, link |
| Duplicate within this backup ([#109](https://github.com/timabell/disk-hog-backup/issues/109)) | hash matches a file already copied in this run | read, hash, link |

Two more things change the balance:

- **First backup or later.** In a first backup every file is new, except duplicates within the backup.
- **File sizes.** A study of 63,398 Windows desktop file systems at Microsoft, 2000–2004, found that "most bytes are concentrated in a small number of large files" ([Agrawal et al., FAST '07](http://usenix.org/event/fast07/tech/full_papers/agrawal/agrawal_html/index.html)). Its authors say it's "unclear to what extent they can be generalized to non-Windows operating systems", and it predates today's home folders, so this is assumed to hold rather than known. The design report's counts of files and bytes under and over the memory limit (see Stats) will show it for each run.

## Cost model

Every option below can be written as counts of a few basic operations. The environment only sets how much each one costs.

| Operation | Name | Notes |
|---|---|---|
| Source metadata call (`stat`, `open`) | `SrcMeta` | |
| Source read of S bytes | `Read` | |
| Source re-read | `Reread` | from the file cache if the file is still there (about the cost of a memory copy), otherwise the same as `Read` |
| Hash S bytes | `Hash` | |
| Backup disk metadata call (`stat`, link, `mkdir`, `chmod`, `utime`) | `DstMeta` | |
| Backup disk write of S bytes | `Write` | |
| Wasted write | `Waste` | `Write` plus deleting the file again |

### Illustrative costs

These figures make the trade-offs concrete. Cited figures are best cases from specifications; assumed ones are marked and should be replaced by measurements where possible.

| Setup | `Read` per GB | `Write` per GB | `DstMeta`, cold cache | `Hash` per GB |
|---|---|---|---|---|
| *SSD to USB HDD* | ~2s (assumed ~500 MB/s; SATA's limit is 6 Gbit/s, about 600 MB/s, per [Wikipedia](https://en.wikipedia.org/wiki/SATA)) | ~7s (up to 140 MB/s for a 2.5" 5400 rpm drive, per [Seagate's BarraCuda 2.5 datasheet](https://www.seagate.com/content/dam/seagate/en/content-fragments/products/datasheets/barracuda-2-5/barracuda-2-5-DS1907-4-2507US-en_US.pdf), as quoted in search results; the PDF's own text couldn't be extracted to check) | ~17ms (about 12ms average seek for mobile drives plus 5.56ms rotational latency at 5400 rpm, per [Wikipedia](https://en.wikipedia.org/wiki/Hard_disk_drive_performance_characteristics)) | ~0.9s (1.1 GB/s, measured on the development machine) |
| *HDD to USB HDD* | ~7s (assumed: same class of disk as the backup disk) | ~7s | ~17ms on both disks | ~0.9s (assumed: same as above) |
| *Slow-CPU laptop* | ~2s (assumed) | ~2.5s (assumed ~400 MB/s; USB 3.2 Gen 1 signals at 5 Gbit/s, per [Wikipedia](https://en.wikipedia.org/wiki/USB_3.0)) | under 1ms (assumed) | ~3s (assumed ~300 MB/s; no published figure found. `openssl speed md5` on such a machine would settle it) |
| *Network share* | | | one round trip, ~1ms on a LAN (assumed) | |

On an encrypted backup disk, `Write` and `DstMeta` also include the encryption, which these figures don't.

The numbers that matter most are the ratios. With these figures, on *SSD to USB HDD*, writing a byte costs about 3.5 times as much as reading it. On *HDD to USB HDD*, about the same. On the *slow-CPU laptop*, hashing a byte costs more than reading or writing it.

## Decisions

The solution space splits into seven decisions. They're mostly independent; where they interact, it's noted, and the interactions are summarised at the end. Options have short names in bold, used throughout.

### Link or write: when to decide

**Options**

- **Stream** (today's behaviour, give or take the cancel)
  - Read, hash and write in one pass.
  - If the hash turns out to exist already, delete the copy and link.
- **Hash first**
  - Read and hash the file.
  - If the hash is known, link.
  - Otherwise read it again, hashing again, and write it.
- **Memory + hash first**
  - Small files (under a memory limit):
    - read into memory and hash
    - then link, or write from memory
  - Large files:
    - read and hash
    - if the hash is known, link
    - otherwise read again and write
    - in a first backup, copy in one pass instead, as no earlier set can hold them
    - but with **Include this run** (see Duplicates), a large file can still duplicate one copied earlier in the same backup; then the copy is replaced with a link afterwards, a wasted write
- **Memory + stream**
  - Small files: as in **Memory + hash first**.
  - Large files: as in **Stream**:
    - read, hash and write in one pass
    - if the hash turns out to exist already, replace the copy with a link

```mermaid
flowchart LR
    subgraph S1 [Stream]
        a1[Read, hash<br/>and write] --> a2{Hash known?}
        a2 -- yes --> a3[Delete copy, link]
        a2 -- no --> a4[Keep copy]
    end
    subgraph S2 [Memory + hash first]
        c0{Small?} -- yes --> c1[Read into memory<br/>and hash] --> c2{Hash known?}
        c2 -- yes --> c3[Link]
        c2 -- no --> c4[Write from memory]
        c0 -- no --> c5[Read and hash] --> c6{Hash known?}
        c6 -- yes --> c7[Link]
        c6 -- no --> c8[Read again, write]
    end
    subgraph S3 [Memory + stream]
        d0{Small?} -- yes --> d1[Read into memory<br/>and hash] --> d2{Hash known?}
        d2 -- yes --> d3[Link]
        d2 -- no --> d4[Write from memory]
        d0 -- no --> d5[Read, hash<br/>and write] --> d6{Hash known?}
        d6 -- yes --> d7[Delete copy, link]
        d6 -- no --> d8[Keep copy]
    end
```

**Hash first** is left out of the diagram, as it's never better than **Memory + hash first** (see below).

**Operations per file case.** "New content" includes files changed in place. Unchanged files are the same for every option, and covered by Unchanged files, below.

| File case | Stream | Hash first | Memory + hash first | Memory + stream |
|---|---|---|---|---|
| New content, small | `Read Hash Write` | `Read Hash Reread Hash Write` | `Read Hash Write` | `Read Hash Write` |
| New content, large | `Read Hash Write` | `Read Hash Reread Hash Write` | `Read Hash Reread Write` (first backup: `Read Hash Write`) | `Read Hash Write` |
| Existing content, small (touched, moved, reverted, duplicate) | `Read Hash Waste` + link | `Read Hash` + link | `Read Hash` + link | `Read Hash` + link |
| Existing content, large | `Read Hash Waste` + link | `Read Hash` + link | `Read Hash` + link (duplicate within a first backup: `Read Hash Waste` + link) | `Read Hash Waste` + link |

**What the table shows**

- **Hash first** is never better than **Memory + hash first**, and **Stream** is never better than **Memory + stream**, so both drop out.
- For small files, **Memory + hash first** and **Memory + stream** are the same and do the least work possible.
- For large files there are only two ways to go, without a size index to rule matches out cheaply: read the file twice, or risk writing it for nothing. **Memory + hash first** re-reads (`Reread`) every large file with new content. **Memory + stream** wastes a write (`Waste`) on every large file whose content already exists.

Per GB, with the illustrative costs, if neither cost is softened by the OS's caching:

| Setup | Memory + hash first: extra re-read for large new content | Memory + stream: extra write for large existing content |
|---|---|---|
| *SSD to USB HDD* | ~2s | ~7s |
| *HDD to USB HDD* | ~7s | ~7s |
| *Slow-CPU laptop* | ~2s | ~2.5s |

Both figures are worst cases, and the OS's caching softens both, by amounts that haven't been measured:

- **The re-read may come from the file cache.** A large file that fits in free memory is likely still cached when it's read the second time, so the re-read costs about a memory copy rather than a disk read. Files bigger than free memory, such as large VM images, are re-read from the disk.
- **A wasted write may never reach the disk.** The copy is deleted soon after it's written, and data that hasn't been written out yet when a file is deleted is expected to be dropped rather than written (not checked against a source). So with **Flush at end**, a wasted write smaller than the OS's limit of unwritten data may cost little more than a memory copy. **Background flushes** (see Flushing) start writing it out early, which makes the waste real.

So per byte the two are closer than the table suggests, and which is cheaper depends on file sizes against free memory, and on flushing.

**The cost when a case happens decides it, not how often.** Large files changing in place and large files being moved or touched may both be rare, but neither should be expensive when it does happen. So compare each option's extra cost per event against the least work possible for that case, with the illustrative costs on *SSD to USB HDD*, per GB, ignoring caching:

| Event | Least work possible | Memory + hash first | Memory + stream |
|---|---|---|---|
| Large file new or changed in place | `Read Hash Write`, ~10s | ~12s: an extra read on every one, about 20% more | ~10s: the least possible |
| Large file moved, touched or reverted | `Read Hash` + link, ~3s | ~3s: the least possible | ~10s: as if the file were new, about 3.4 times the least possible |

- **Memory + hash first** adds a re-read to every large file with new content, whether or not it's ever matched. On *HDD to USB HDD*, where the re-read is from a hard disk, that's about 50% more.
- **Memory + stream** never does more for any file than copying it as new, which is what a first backup of that file costs anyway, and what any new large file costs. Its extra cost falls only on large files whose content already exists.

For example, a 20GB VM image changed in place costs **Memory + hash first** about 40s of extra reading every time it changes. Renaming a 20GB folder of videos costs **Memory + stream** about 140s of wasted writing, which is the time it would take to back that folder up for the first time.

So **Memory + stream** keeps new and changed content, the work every backup has to do, at the least possible cost, and caps the cost of a move or touch at that of a fresh copy. **Memory + hash first** makes the first case slower to make the second cheaper. For large files that stay cached the difference is smaller (see above), and **Memory + stream** still has the simpler behaviour: every file is read once, whatever the cache holds. The stats count both costs (Waste, and bytes of large new content), so the comparison can be checked on real runs.

A per-file guess, such as hashing first only when the same path existed before with the same size, doesn't help: a VM image changed in place matches that too.

**Memory limit.** Under **Memory + stream**, the limit decides which files are always written without risk of waste. A higher limit covers more files, at the cost of holding them in memory while in flight. 64MB is assumed as the default, as a setting.

### Unchanged files: how they're recognised, and how many backup disk calls that takes

- **Stat every version** (as now). `stat` every version of the path in every set, `stat` the matching copy again, link, then `stat` the new link. About 13 `statx` calls per unchanged file were counted in total, several on the backup disk.
- **Stat once.** `stat` the same path in the most recent set; only look at older sets if that misses. Reuse that one result for the permissions and times check. Don't `stat` the new link: it shares the inode, so its metadata is already known.
- **Index file** recording size and mtime with each set, so no backup disk calls are needed to recognise unchanged files. **Ruled out** by the simple storage constraint.

`--full-hash`, already on main, skips the shortcut and hashes everything. It's the user's choice, not an alternative.

**Trade-off.** In an incremental run nearly every file is unchanged, so each backup disk call saved per file is multiplied by the number of files. As an upper bound on *SSD to USB HDD*: if every call were a cold seek (~17ms), saving two calls per file over 100,000 files would save about 57 minutes. In practice the directory and inode caches may absorb many of these calls; how many isn't known. **Stat once** has no downside other than the code change.

### Backup disk order: what the backup disk does when

On a hard disk, the backup disk does three kinds of work, in different places on the disk:

- **Reading earlier sets' metadata**: the `stat` of each file's previous copy, and the folders it's in.
- **Writing new data**: large writes, mostly done later by the OS in the background (see Concurrency).
- **Writing metadata**: new folders and folder entries, and, for each hardlink, the link count in the *earlier* copy's inode, which lives with the earlier set.

Every switch between distant places costs a seek (~17ms in the illustrative costs). The OS's background writing of new data runs at the same time as the program's metadata calls, so the disk can end up switching between the new data and the earlier sets' inodes over and over: thrashing. On hard disks that use shingled magnetic recording (SMR), small scattered writes cost more again: "a single write request may trigger a cascade of rewrites over a sequence of adjacent tracks" ([Wikipedia](https://en.wikipedia.org/wiki/Shingled_magnetic_recording)).

The filesystem helps with one part of this. On ext4, "all the inodes in a directory are placed in the same block group as the directory, when feasible", and it "tries to keep a file's data blocks in the same block group as its inode" ([ext4 allocators](https://docs.kernel.org/filesystems/ext4/allocators.html)). So one folder's entries in an earlier set should sit near each other, where ext4 managed to place them that way, and looking them up together should read one area of the disk.

btrfs works differently. It is "a modern copy on write (COW) filesystem" ([btrfs introduction](https://btrfs.readthedocs.io/en/latest/Introduction.html)) and "uses a single set of btree manipulation code for all metadata in the filesystem" ([btrfs B-trees](https://btrfs.readthedocs.io/en/latest/dev/dev-btrees.html)), so changed metadata is written to new places rather than updated where it was. The ext4 reasoning about a folder's entries sitting together doesn't carry over, and how btrfs behaves under this workload hasn't been looked into.

**Options**

- **File by file** (as now). The walker handles each file in turn: look it up in the earlier set, then link it, or read, hash and write it. When it meets a subfolder it goes into it straight away, then comes back.
- **Folder by folder.** For each folder: look up all its files in the earlier set first, then link the unchanged ones, then read, hash and write or link the rest, and only then go into its subfolders. It needs a plan of the folder's files in memory. A folder with a very large number of files would need that plan capped and done in batches.
- **Plan everything first.** Walk the whole source and do all the lookups, then all the links, then all the writes. The fewest switches between areas of the disk, but it holds a plan for every file in memory, delays the first write until the whole source has been walked, and gives the source longer to change between the plan and the copy.

**Trade-off.** **Folder by folder** is likely to gain little over **File by file**:

- **File by file already looks up a folder's files one after another.** In an incremental run nearly every file is unchanged, so consecutive lookups land in the same folder of the earlier set. The order only breaks at subfolders: one extra jump away and back per subfolder, not per file.
- **The writes between lookups are expected not to make the program wait.** New file data is written in the background (see Concurrency). Links and new folder entries are metadata changes, which are also expected to reach the disk later rather than during the call; this hasn't been checked against a source for ext4 or btrfs. If so, the seeks the program waits for are the lookups that miss the cache, and those already come in folder order.
- **Neither option controls the OS's background writing**, which runs alongside the lookups whatever order the program uses. If thrashing happens, that is the more likely cause, and Flushing is the decision that affects it.

So the lever on seeks is making fewer lookups (**Stat once**), not reordering them. How much thrashing costs hasn't been measured; the stats are designed to show it (see Stats), and **Folder by folder** or **Plan everything first** can be revisited if reports show it.

### Concurrency

**What one thread gets for free**


The operating system already does some of the work in the background that threads would otherwise be needed for. Linux, macOS and Windows all do these three things for ordinary file reads and writes:

- **Read-ahead.** When a program reads through a file in order, the OS reads further into the file than was asked for, in the background, so later reads are often already in memory.
  - Linux: [LWN on readahead](https://lwn.net/Articles/888715/) ("A core idea in readahead is to take a risk and read more than was requested", and for a sequential stream "all readahead requests will be fully asynchronous").
  - macOS: XNU's [`vfs_cluster.c`](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/vfs/vfs_cluster.c) (`cluster_read_ahead`, "maximum bytes for read-ahead"), and the [`F_RDAHEAD`](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html) option that turns it on and off per file.
  - Windows: the cache manager's [`CcScheduleReadAhead`](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ccschedulereadahead), and [Raymond Chen on `FILE_FLAG_SEQUENTIAL_SCAN`](https://devblogs.microsoft.com/oldnewthing/20120120-00/?p=8493), which describes the cache manager prefetching, and prefetching twice as much when that flag is set.
- **Write-back.** A write copies the data into memory and returns. The OS writes it to the disk later, and a program only has to wait once a limit of unwritten data is reached.
  - Linux: [`dirty_background_ratio` and `dirty_ratio`](https://docs.kernel.org/admin-guide/sysctl/vm.html) (at the first, "the background kernel flusher threads will start writing out dirty data"; at the second, "a process which is generating disk writes will itself start writing out dirty data").
  - Windows: [File caching](https://learn.microsoft.com/en-us/windows/win32/fileio/file-caching) ("write operations write file data to the system file cache rather than to the disk", flushed later by the lazy writer).
  - macOS: no official current documentation found. An [Apple developer forums answer](https://developer.apple.com/forums/thread/763058) says data accepted by the unified buffer cache reaches the disk later, at a time chosen by the OS, and the [`F_FULLFSYNC`](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fcntl.2.html) option exists to force buffered data out.
- **File cache.** Data that was just read stays in memory, so reading it again soon after doesn't touch the disk, unless there wasn't room to keep it.
  - Linux: readahead loads data into the page cache, per the [LWN article](https://lwn.net/Articles/888715/) above.
  - macOS: Apple's (retired) [File-System Performance Tips](https://developer.apple.com/library/archive/documentation/Performance/Conceptual/FileSystem/Articles/FilePerformance.html) ("By default, the system maintains a buffer cache with the data most recently read from disk").
  - Windows: [File caching](https://learn.microsoft.com/en-us/windows/win32/fileio/file-caching) ("file data that is frequently read will stay accessible in the system file cache").

How much each OS reads ahead and how much unwritten data it allows differ, and haven't been compared here.

Windows has one difference that matters here. With Defender's real-time protection, "Opening a file initiates a real-time protection scan", and the scan runs while the open is being processed ([Defender performance mode](https://learn.microsoft.com/en-us/defender-endpoint/microsoft-defender-endpoint-antivirus-performance-mode); that page's faster mode only applies to Dev Drives, not normal NTFS volumes). So every file the tool opens costs more on Windows. That makes per-file work a bigger share of a run there, which raises the value of **Stat once**.

What one thread can't do:

- **Wait on both disks at once.** When metadata calls (`stat`, `open`, link) miss the cache, the program waits for the disk. While one thread waits on the backup disk, the source is idle, and the reverse.
- **Hash on one core while copying data on another.** While the OS's read-ahead and write-back keep up, reads and writes copy data in and out of memory, which is expected to be quick next to hashing, so there would be little to overlap. Not measured.

**Options**

| Option | What it overlaps that one thread doesn't | Helps most | Cost |
|---|---|---|---|
| **One thread** | nothing beyond the OS's background reads and writes | | none |
| **Hasher thread** | hashing with memory copies | *Slow-CPU laptop*, a little | a thread and a channel |
| **Two threads**: source and destination, with a byte-bounded queue | source metadata calls and reads with backup disk calls and writes | *HDD to USB HDD*, where both disks seek | two threads, a queue, keeping jobs in order (a folder before its files), and busy/wait stats |
| **Worker pools**: N source and M destination workers | many calls in flight on each disk | *Network share* | the most code. More than one destination worker would make a hard disk seek between files, so the right counts depend on the hardware |

**Trade-off.** Each option saves at most the time of the work it overlaps:

- **Hasher thread** saves at most the time spent copying data in and out of memory alongside hashing.
- **Two threads** saves at most the smaller of the source time and the backup disk time. On *SSD to USB HDD* the source is quick, so that's small. On *HDD to USB HDD* both disks seek, so it could be up to half an incremental run (the most it can be, when the two take equal time).

With **One thread**, the stats measure exactly these times, so they show what the other options would save on a user's own hardware.

### Duplicates: what they're matched against

- **Earlier sets only** (as now).
- **Include this run.** Also match files already copied in this run ([#109](https://github.com/timabell/disk-hog-backup/issues/109)). Costs a hash lookup table for the current run, held in memory. It also puts more links on one inode: every identical file in a run, such as empty files, links to the same copy, and that inode is linked again in every later set. Filesystems cap the links per inode (65,000 on ext4, per the comment on `link_or_copy` in the code; not checked against a source here). Main already falls back to copying when the cap is hit (`link_or_copy`), and the stats count it, so this costs some copies rather than failing.

**Interaction with Link or write.** With **Memory + stream**, small duplicates are caught before writing. A large duplicate has already been written while hashing, so it's replaced by a link afterwards: a wasted write (`Waste`), but the space is saved.

### Flushing

The OS holds unwritten data in memory (problem 4), so without flushing, the measured write time and the progress rate reflect memory, not the disk.

- **Flush at end** (as now). `syncfs` at the end of the set only.
- **Waiting flushes.** Also flush large copies every few hundred MB, waiting for each flush (`fdatasync`).
- **Background flushes.** Also start flushing large copies every few hundred MB without waiting, and only wait for ranges written earlier. On Linux, [`sync_file_range`](https://man7.org/linux/man-pages/man2/sync_file_range.2.html) does this: `SYNC_FILE_RANGE_WRITE` will "Initiate write-out of all dirty pages in the specified range", and `SYNC_FILE_RANGE_WAIT_BEFORE` waits for write-out already submitted. Its man page warns that it is "not suitable for data integrity operations" and "should not be used in portable programs". That's acceptable here because it's only for pacing and honest rates: the `syncfs` at the end of the set still provides durability.

**Interaction with Link or write.** **Background flushes** make wasted writes of large files reach the disk, where with **Flush at end** some might have been dropped before being written (see Link or write). That's accepted to get honest rates; the Waste figure in the stats measures it.

**Interaction with Concurrency.** **Waiting flushes** make the program wait for the disk at each flush, which throws away the background writing that **One thread** relies on. **Background flushes** keep the disk busy while the program reads and hashes, and stop unwritten data building up. Equivalents on macOS and Windows haven't been checked.

**Interaction with Backup disk order.** Flushes affect when the disk writes new data, and so when it switches away from earlier sets' metadata. How much they matter is unknown. Without them, Linux writes unwritten data on its own schedule: once there's enough of it ([`dirty_background_ratio`](https://docs.kernel.org/admin-guide/sysctl/vm.html)), and once it's old enough ("Data which has been dirty in-memory for longer than this interval will be written out next time a flusher thread wakes up", [`dirty_expire_centisecs`](https://docs.kernel.org/admin-guide/sysctl/vm.html)). So the tool's flushes may change the switching a lot or hardly at all. The flush interval is a setting, and the average `DstMeta` time and the `Write` rate show whether changing it makes a difference.

### Stats: what a run records

Only one setup is available to test on, so most of this ADR is reasoned. Runs on other people's hardware, reported in GitHub issues, are how the reasoning gets checked and the next design decided. So the stats have to record enough to place a run in the problem space and measure the cost model, and be safe and easy to share.

- **Per-thread timings** (as now). They only cover streamed copies (problem 3), and record nothing about the environment, the workload or the settings.
- **Design report.** Records every part of the problem space and cost model, as below, as plain numbers. The bar charts drawn next to the current timings go.

| Part | Records | Answers |
|---|---|---|
| Environment | OS and version, CPU model and core count, memory, each disk's storage stack (filesystem, any encryption layer such as LUKS, and the physical disk underneath, since the filesystem sits on the encrypted mapping rather than the disk), whether each physical disk reports itself as rotational (on Linux, `/sys/block/<dev>/queue/rotational`, which "is used to stat if the device is of rotational type or non-rotational type", per the [kernel docs](https://www.kernel.org/doc/html/v5.7/block/queue-sysfs.html)), tool version | which setup the run belongs to |
| Settings | the value of every config option, including defaults the user didn't set (for example the memory limit, the flush interval, `--full-hash`, auto-delete) | which settings the numbers were measured with, so runs can be compared and settings tuned |
| Workload | count and bytes for each file case (unchanged, new content, touched, moved, reverted, duplicate), count and bytes of files under and over the memory limit, files copied because of the link cap, first backup or later | how often each case happens, and so how much each option's per-event cost adds up to |
| Time | time in each category below; with **One thread**, they add up to the run time | where the time went |
| Calls | for each operation (`SrcMeta`, `Read`, `Hash`, `DstMeta`, `Write`), the number of calls and the average time per call | whether calls mostly hit the cache (microseconds) or the disk (milliseconds). Thrashing would show as an average `DstMeta` time in milliseconds and a `Write` rate well below the disk's own speed |
| Rates | MB/s for reads, writes and hashing | how each compares with the disk and CPU specs |
| Waste | bytes and count of files written, then replaced by a link | the cost **Memory + stream** accepts |
| Verdict | the largest category, and the most **Hasher thread** or **Two threads** could save | what to try next |

The time categories match the cost model:

| Category | Covers |
|---|---|
| Source metadata (`SrcMeta`) | walking folders, reading `.dhbignore`, `stat`, `open` |
| Source reads (`Read`) | reading file data |
| Hashing (`Hash`) | MD5 |
| Backup disk metadata (`DstMeta`) | `stat`, link, `mkdir`, `chmod`, `utime`, `open`, close |
| Backup disk writes (`Write`, `Waste`) | writing file data, wasted writes counted separately |
| Final sync | `syncfs` before and after completing the set |
| Auto-delete | finding and deleting old sets |
| Other | hash lookups, writing the MD5 list, terminal output |

**Sharing.** The report is written to the stats file beside the set, as now, plus a section that's safe to paste into a GitHub issue: no file paths, and no host name (the stats file records the host now, which can identify a person). The README and an issue template for performance reports would ask for that section.

**Interaction with Concurrency.** With **One thread** the time categories add up to the run time. With more threads, each thread's time has to be split into busy and waiting, and the report gets harder to read.

### Interactions

| Decisions | Interaction |
|---|---|
| Link or write, and Concurrency | With the OS writing in the background, a **Hasher thread** has little to overlap |
| Link or write, and Duplicates | Large duplicates within a backup cost a wasted write under **Memory + stream** |
| Link or write, and Flushing | **Background flushes** make wasted writes reach the disk, which **Flush at end** might have avoided |
| Concurrency and Flushing | **Waiting flushes** throw away the OS's background writing that **One thread** relies on |
| Flushing and Backup disk order | Flushes affect when the disk switches to writing new data; how much, against the OS's own schedule, is unknown |
| Unchanged files and Backup disk order | **Stat once** cuts the lookups that miss the cache, which are the seeks the program waits for; reordering them is expected to gain little |
| Concurrency and Backup disk order | **Two threads** would let a destination thread group and order backup disk work freely |
| Concurrency and Stats | **One thread** makes the time categories add up to the run time |
| Unchanged files and the storage goal | The simple storage constraint rules out an **Index file** |
| Unchanged files and Windows | Opening files costs more on Windows, so **Stat once** saves more there |

## Decision

| Decision | Choice | Rests on | Checked by |
|---|---|---|---|
| Link or write | **Memory + stream**, 64MB limit | keeping new and changed content at the least possible cost, with moves, touches and reverts of large files costing no more than a fresh copy | Waste, against bytes of large files with new content (what **Memory + hash first** would have re-read) |
| Unchanged files | **Stat once** | nothing beyond the code change | `DstMeta` calls per file and their average time |
| Backup disk order | **File by file** (no change) | lookups already coming in folder order, and metadata writes not making the program wait | average `DstMeta` time, and the `Write` rate against the disk's own speed |
| Concurrency | **One thread**, with hashing kept as a separate component (feed it bytes, get the digest) so **Hasher thread** is a small change | the OS's background reads and writes covering data, and source metadata being cheap | source metadata time against backup disk metadata time; if both are large, **Two threads** would help |
| Duplicates | **Include this run** | large duplicates within one backup being rare | Waste from duplicates, and files copied because of the link cap |
| Flushing | **Background flushes** on Linux, with the interval as a setting (a few hundred MB assumed as the default); **Flush at end** elsewhere until equivalents are checked | that starting write-out early gives honest rates without making thrashing worse | the `Write` rate matching the disk's speed, and the average `DstMeta` time, across different intervals |
| Stats | **Design report** | users and the maintainer running it on real backups and posting reports | whether reports arrive, and whether they settle the questions in this table |

## Consequences

- **Less code in the copy path.** The threads, channels, cancel flag, global memory counter and their stats go. `doc/threading.md` and ADR-001 become history.
- **Every file is read once.**
- **No wasted writes for small files.** A large file whose content already exists (moved, touched, reverted or duplicated) is written, then replaced by a link.
- **Hashing runs in line.** On a slow CPU it adds to the run time, but each byte is hashed once.
- **Metadata calls on the two disks never overlap.** The OS's background writes to the backup disk still run while the program works on the source. **Two threads** is the fix if this turns out to matter.
- **Network shares are not well served.** Out of scope for now.
- **More code in the stats**, to record the environment, settings, workload and call counts and times.
- **Storage is unchanged.**

## Implementation order

Each step can ship on its own:

1. **Design report.** It works with the current pipeline too, so it shows the effect of the later steps, and users can start sending reports straight away. Until step 3, streamed copies run on three threads at once, so their time categories overlap and won't add up to the run time; the report should say so.
2. **Stat once.**
3. **Memory + stream**, **One thread** and **Include this run**: replace `stream_with_unified_pipeline` and its threads. Mark ADR-001 superseded and update `doc/threading.md`.
4. **Background flushes.**
5. **Buffered terminal output:** keep logging every file while the tool is in active development, but buffer the output and redraw progress on a timer.

### Where the evidence will come from

There's no controlled benchmark setup. Evidence comes from real backups:

- **The maintainer's own runs**, *SSD to USB HDD*, on several backup disks used in rotation. Most runs are incrementals with whatever data has changed naturally since that disk's last backup. A disk is occasionally wiped, which gives a first backup. The disks are a mix of ext4 and btrfs, both on LUKS, so reports from different disks also compare the two filesystems under similar workloads. VM disk images are excluded from these backups, so they won't show large files changing in place.
- **Reports from users**, posted to GitHub issues, from their own hardware and data.

Each run writes its design report to the stats file beside the set, and the stats file is kept even after auto-delete removes the set. So each backup disk builds up a history of reports, and file cases such as a renamed folder show up in the workload counts when they happen, rather than being staged.

Two consequences:

- **Changes are judged by comparing reports from before and after**, on the same disk with a similar workload. Each report records the workload, so like can be compared with like.
- **Cases nobody hits stay unchecked.** If no reports show large files changing in place or being moved, the per-event costs above stay reasoning, and the ADR should be revisited if reports show otherwise.

## Related issues

- [#64](https://github.com/timabell/disk-hog-backup/issues/64), [#66](https://github.com/timabell/disk-hog-backup/issues/66): small files are hashed in memory before writing (**Memory + stream**), so they're never written for nothing. The memory limit sets where that stops, and is a setting.
- [#70](https://github.com/timabell/disk-hog-backup/issues/70), [#82](https://github.com/timabell/disk-hog-backup/issues/82), [#71](https://github.com/timabell/disk-hog-backup/issues/71): the design report's categories are what a live display would show.
- [#57](https://github.com/timabell/disk-hog-backup/issues/57): the Hashing category shows whether MD5 is ever the limit. Switching hash would lose `md5sum -c` compatibility.
- [#109](https://github.com/timabell/disk-hog-backup/issues/109): **Include this run**.
- [#55](https://github.com/timabell/disk-hog-backup/issues/55) (temp filename for unfinished copies): the `wip_` set prefix covers this at set level, and the sync now on main closes the remaining gap. Suggest closing it, or rewording it as "durability".
- [#69](https://github.com/timabell/disk-hog-backup/issues/69) (locations and names for hash files): unaffected. This design adds no new files.
