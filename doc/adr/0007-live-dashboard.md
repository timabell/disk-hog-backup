# ADR-007: Live Dashboard While Backing Up

**Date:** 2026-12-28

## Status

Accepted. Depends on [ADR-006](0006-copy-pipeline-design.md), whose design report records the numbers this dashboard shows. For [#82](https://github.com/timabell/disk-hog-backup/issues/82), with [#70](https://github.com/timabell/disk-hog-backup/issues/70) and [#71](https://github.com/timabell/disk-hog-backup/issues/71).

## Context

While a backup runs, the tool prints two log lines per file and redraws a one-line progress status on stderr:

```
Progress: 0.50GB of 1.00GB (50.0%) @ 250.00MB/s | Time: elapsed …, remaining …, ETA … | Free: 2.0 GiB
```

The total comes from walking the source before the backup starts (`calculate_total_size`). Everything else (pipeline timings, outcomes, disk space after the run) only appears in the summary at the end.

[#82](https://github.com/timabell/disk-hog-backup/issues/82) asks for a text UI showing disk space, rates, performance, and backup sets (current, new, deleted), perhaps tiled with a scrolling file list. [#70](https://github.com/timabell/disk-hog-backup/issues/70) asks for the pipeline status and current bottleneck live.

ADR-006 decides what a run measures: the environment, settings, workload by file case, time per category, calls and average time per call, rates, waste, and a verdict. This ADR decides how to show those numbers while the run is in progress, so that a user can see both how the backup is going and how well tuned it is, as it happens.

## Goals and constraints

1. **Answer a backup user's questions at a glance**: how far, how long, is it working, is the disk going to fill.
2. **Show tuning live**: where the time is going right now, and what's limiting the speed, using the same terms as ADR-006's design report, so what's seen live matches the report afterwards.
3. **Keep the verbose log.** While the tool is in active development, every file is logged, and the log must stay readable and scrollable after the run.
4. **Don't slow the copy.** The dashboard must not add work to the copy path beyond what ADR-006's counters already cost.
5. **Still work without a terminal**: under cron, systemd, or with output piped to a file.
6. **Keep it simple**, and use libraries rather than hand-rolling terminal handling.

## What to show

Each panel answers a question a user has during a backup. "Now" means over the last few seconds (see Live values, below); "run" means since the start.

| Panel | Question | Shows |
|---|---|---|
| Progress | How far, how long? | bytes done of the total, percent, files done, elapsed, ETA, rate now and over the run |
| Outcomes | What is it doing with my files? | counts and bytes per ADR-006 file case: unchanged (linked), new content (copied), touched, moved or reverted, duplicate (linked by hash), wasted writes, copies because of the link cap; plus skipped (ignored, inaccessible, vanished) |
| Recent files | What just happened, file by file? | a scrolling list of the last few files (the most recent at the bottom): outcome, size, how long the file took, and its path. The log above scrolls too fast to read in a run of small files, and is pushed out of view; this list stays in place, and a file that took much longer than its neighbours stands out |
| Backup disk | Will it fit? | free space, bytes written by this run, unwritten data the OS is holding for the disk (on Linux, `Dirty` and `Writeback` in `/proc/meminfo`: "Memory which is waiting to get written back to the disk" and "Memory which is actively being written back to the disk", per the [kernel docs](https://docs.kernel.org/filesystems/proc.html)) |
| Backup sets | What's on the disk? | the set being written, the number of sets and the oldest and newest, sets deleted by auto-delete in this run |
| Time | Where is the time going? | ADR-006's time categories as a share of wall-clock time, now and over the run |
| Calls | Is the disk seeking? | calls per second and average time per call for source and backup disk metadata. Microseconds mean the cache is answering; milliseconds mean the disk is |
| Rates | How fast is each part? | MB/s now for reads, hashing and writes, and the highest seen this run |
| Verdict | What's limiting it? | the largest time category now, in words (for example "waiting on backup disk metadata"), and the most ADR-006's **Hasher thread** or **Two threads** could save |
| Settings | What's it running with? | the settings in effect, as in the design report |

Numbers, not bar charts: the bar charts in the current stats were dropped by ADR-006 as not useful. The one exception is overall progress, where a bar is the quickest thing to read.

The unwritten-data figure matters for tuning: while the OS is still accepting writes into memory, the write rate shown is the rate into memory, not to the disk (ADR-006, problem 4). Showing it next to the write rate makes that visible. Equivalents on macOS and Windows haven't been looked into; the panel leaves the figure out there.

A sketch of the layout, at 100 columns:

```
 dhb-set-20261228-091500 → /media/backup        ███████████░░░░░░░░░  54.2%  ETA 00:12:40
 412.3 GB of 760.6 GB   181,204 of ~330,000 files   elapsed 00:14:58   now 94 MB/s, run 470 MB/s
 ─ Outcomes ──────────────────────────────┬─ Backup disk ──────────────────────────────────────
 unchanged   178,950   398.1 GB  linked   │ free 1.21 TB    written this run 13.9 GB
 new           2,104    13.7 GB  copied   │ unwritten in memory 1.9 GB (OS)
 by hash         148     0.4 GB  linked   │ sets 23 (2025-03-01 … 2026-12-21)
 wasted            2     0.2 GB           │ deleted this run: dhb-set-20250214-…
 skipped          12  (ignored 9, inaccessible 3)
 ─ Time (now / run) ──────────────────────┬─ Calls (now) ─────────────── Rates (now / max) ──
 backup disk meta    71% / 64%            │ src meta  2,310/s  0.04 ms  │ read   96 / 520 MB/s
 backup disk write   18% / 22%            │ dst meta    310/s  2.9 ms   │ hash   96 / 1100 MB/s
 hashing              6% /  8%            │                             │ write  94 / 138 MB/s
 source               5% /  6%            │
 verdict: waiting on backup disk metadata (seeking); Two threads could save at most 5%
 settings: memory limit 64 MB, flush every 256 MB, full-hash off, auto-delete on
 ─ Recent files ─────────────────────────────────────────────────────────────────────────────────
 unchanged   linked     4.1 MB    0.3 ms  Pictures/2026/12/IMG_4410.jpg
 unchanged   linked     3.9 MB   41.2 ms  Pictures/2026/12/IMG_4411.jpg
 moved       linked   212.0 MB    0.4 s   Videos/old-name/clip.mp4
 new         copied    18.4 KB    1.1 ms  Documents/notes/2026-12-28.md
 new         copying    1.8 GB  (62%)     Videos/2026/holiday.mp4
```

The figures are made up to show the layout.

## Decisions

### Form: how it's drawn

- **Status line** (as now). One line redrawn under the log. Room for progress, not for the rest.
- **Inline dashboard.** A fixed-height area at the bottom of the terminal, redrawn in place, with log lines printed above it into the normal scrollback. [ratatui](https://github.com/ratatui/ratatui)'s `Viewport::Inline` does this: it will "Draw the application inline with the rest of the terminal output", and `Terminal::insert_before` is "intended for inline UIs that want to print output (e.g. logs or status messages) above the UI without breaking it" ([`Viewport`](https://docs.rs/ratatui/latest/ratatui/enum.Viewport.html), [`Terminal`](https://docs.rs/ratatui/latest/ratatui/struct.Terminal.html)).
- **Full-screen dashboard.** Takes over the whole terminal (ratatui's `Viewport::Fullscreen`, "Choose this when the Ratatui app should own the whole terminal window"), with the file list as a scrolling panel, as #82 suggests. When it exits, the terminal goes back to what was there before, so the log isn't left in the scrollback; it would need writing to a file to be kept.

**Trade-off.** The log must stay readable after the run (goal 3). **Inline dashboard** keeps every log line in the terminal's scrollback as now, and adds the panels below them. **Full-screen dashboard** has more room and could add panels, but loses the scrollback. **Inline dashboard** is chosen; a full-screen mode can be added later if more room is wanted, reading the same data.

**Library.** ratatui with its crossterm backend. ratatui "was forked from the tui-rs crate in 2023 in order to continue its development" ([README](https://github.com/ratatui/ratatui)), and its docs say "Crossterm is cross-platform and is what most Ratatui applications use by default" ([`Terminal`](https://docs.rs/ratatui/latest/ratatui/struct.Terminal.html)), which covers the later macOS and Windows support. Hand-writing escape codes for a multi-panel layout that adapts to the terminal size is the not-invented-here option, and is ruled out.

### Data: where the numbers come from

- **Events.** The copy code sends an event per file or per operation to the dashboard. Costs a channel send per event on the copy path, and the dashboard has to keep its own totals.
- **Sampled counters.** The copy code only updates ADR-006's counters (atomic totals of time, calls and bytes per category, and counts per file case). A dashboard thread reads them on a timer (a few times a second) and works out the rest.

**Sampled counters** is chosen. It adds nothing to the copy path beyond ADR-006's counters, which the design report needs anyway, and the live view and the final report can't disagree, because they read the same numbers.

**Live values.** Totals since the start answer "how well did the run go", but not "what's happening now": after an hour, a minute of thrashing barely moves the averages. So the dashboard keeps the last few seconds of samples, and works out "now" values (rates, time shares, calls per second, average time per call) as the difference between the newest and the oldest sample. That needs no extra counters, only a short ring of snapshots in the dashboard thread. The window length is a setting, assumed to default to 5 seconds.

**Totals.** The walk before the backup (`calculate_total_size`) counts bytes; it should count files too, so files done can be shown against a total.

**Current file.** The one thing the counters don't hold. The copy code stores the current file's path and size in shared state when it starts each file, which is one write per file. It's shown as the last line of the Recent files panel, with its own progress if it's large.

### Log: where the per-file lines go

The copy code doesn't print. For each file it puts a record into a buffer: path, file case, outcome, size and how long the file took. The dashboard thread drains the buffer on each redraw, formats the records as log lines and inserts them above the dashboard in one batch, and keeps the last few records for the Recent files panel. So the panel costs the copy path nothing beyond the log it already writes, and the log and the panel can't disagree. Every line is still printed (goal 3), but at the redraw rate rather than per line. Without ratatui's optional `scrolling-regions` feature, `insert_before` "clears the viewport so the next Terminal::draw / Terminal::try_draw repaints it" ([`Terminal`](https://docs.rs/ratatui/latest/ratatui/struct.Terminal.html)), so inserting per line would redraw the dashboard for every line, which in a run of small files is every file.

If the buffer fills because the terminal can't keep up, the copy waits rather than dropping lines. Whether that ever happens hasn't been measured; the time would show in ADR-006's Other category.

**Update, 2026-12-30.** In use, inserting every file's line above the dashboard made it flicker constantly: in a run of small files that's hundreds of lines per redraw, and each insert scrolls the screen and redraws the whole dashboard. So nothing is printed above the dashboard any more. The Recent files panel became a Log panel: the last few lines of the whole log (files, skipped paths, warnings, and the lines before and after the copy), with the file in progress last. Every line still goes to the `<set>.log` file written beside each set, which meets goal 3 better than the terminal's scrollback did, and the warnings are repeated after the summary. Each draw is sent as a synchronized update, so terminals that support it show it all at once.

A logging library ([#71](https://github.com/timabell/disk-hog-backup/issues/71)) can feed the same buffer later; this ADR doesn't depend on that choice.

### Without a terminal

If stdout or stderr isn't a terminal (Rust's [`IsTerminal::is_terminal`](https://doc.rust-lang.org/std/io/trait.IsTerminal.html), "Returns `true` if the descriptor/handle refers to a terminal/tty", stable since 1.70.0), there's no dashboard: log lines are written as plain, buffered lines, as ADR-006 decides, and the design report is written at the end as usual. A `--no-dashboard` flag gives the same in a terminal.

If the terminal is too small for the panels, the dashboard shows the Progress panel alone. The inline viewport's height "is clamped to the current terminal height" ([`Viewport`](https://docs.rs/ratatui/latest/ratatui/enum.Viewport.html)).

### Interaction

- **View only.** No keys; Ctrl-C stops the backup as now.
- **Keys to change settings live**, such as the flush interval. Rejected for now: the design report records one set of settings per run, and a run with settings changed partway through couldn't be compared with others. Tuning is done between runs, using what the dashboard and report show.

**View only** is chosen.

## Decision

| Decision | Choice |
|---|---|
| Form | **Inline dashboard**, ratatui with crossterm, nothing printed above it; the last lines of the log in its Log panel, all of them in the log file (update, 2026-12-30) |
| Data | **Sampled counters**: ADR-006's counters read a few times a second, with "now" values from a short ring of samples |
| Log | a record per file, buffered; the last few lines of the log shown in the Log panel, every line kept in the log file (update, 2026-12-30) |
| Without a terminal | plain buffered lines, as ADR-006; `--no-dashboard` to choose that in a terminal |
| Interaction | view only |

## Consequences

- **Two new dependencies**, ratatui and crossterm.
- **One more thread**, for the dashboard. It only reads counters and the log buffer, so it doesn't change ADR-006's single-thread copy path.
- **What's seen live matches the report**, since both read the same counters and use the same categories.
- **Tuning problems show while they happen**, such as backup disk metadata calls slowing to milliseconds, or the write rate dropping once the OS stops taking writes into memory.
- **The log stays in the scrollback**, as now.
- **Rendering is a function of a snapshot of the counters**, so it can be tested by rendering made-up snapshots, without running a backup.
- **Linux-only figures** (unwritten data) are left out on other OSes until equivalents are found.

## Implementation order

1. ADR-006's design report counters (ADR-006, step 1).
2. The log buffer, with plain buffered output (ADR-006, step 5). This also moves printing out of the copy code.
3. The dashboard thread, with the Progress and Recent files panels, replacing the status line.
4. The remaining panels.

## Related issues

- [#82](https://github.com/timabell/disk-hog-backup/issues/82): this ADR. The scrolling file list is the Log panel, with the full log in the log file (update, 2026-12-30).
- [#70](https://github.com/timabell/disk-hog-backup/issues/70): the Time, Calls, Rates and Verdict panels. Its comment links a [discussion on stdout and stderr](https://unix.stackexchange.com/questions/331611/do-progress-reports-logging-information-belong-on-stderr-or-stdout) for progress output; the dashboard is only shown when both are terminals, so it doesn't mix into redirected output.
- [#71](https://github.com/timabell/disk-hog-backup/issues/71): a logging library could feed the log buffer.
- [#56](https://github.com/timabell/disk-hog-backup/issues/56) (closed): the progress, remaining and ETA figures it added stay, in the Progress panel.
