# Ignoring files

To leave files and folders out of the backup, list them in a file called `.dhbignore`. It works much like a `.gitignore`. Nothing is ignored by default.

## Where to put it

- A `.dhbignore` in the source folder applies to the whole backup.
- A `.dhbignore` in a subfolder applies within that subfolder, on top of the patterns from the folders above it.

The `.dhbignore` files themselves are backed up.

Ignored folders aren't looked inside at all, which also saves the time of reading them. Each ignored path is logged as `Ignoring: …` and listed again at the end of the run.

## Patterns

One pattern per line. Blank lines, and lines starting with `#`, are skipped. Spaces at the start and end of a line are removed.

| Pattern | Matches |
|---|---|
| `name` | a file or folder called `name`, at any depth |
| `*.tmp` | `*` matches any characters within one name, but not across a `/` |
| `file?.txt` | `?` matches any one character |
| `[Tt]rash`, `img[0-9]`, `[!a]*` | `[...]` matches one character from a set or range; `[!...]` one character not in it |
| `build/` | a trailing `/` only matches folders |
| `/tmp` | a leading `/` only matches at the top of the folder the `.dhbignore` is in |
| `.local/share/Trash` | a `/` in the middle also anchors the pattern to the folder the `.dhbignore` is in |
| `!important.log` | a leading `!` keeps a path that another pattern would ignore |

Matching is case-sensitive: `*.JPG` doesn't match `photo.jpg`.

### How `!` differs from `.gitignore`

- **A matching `!` pattern always wins**, wherever it is in the file. In a `.gitignore` the last matching line wins; here `!important.log` keeps `important.log` whether it comes before or after `*.log`.
- **It can't bring back a file inside an ignored folder.** An ignored folder isn't looked inside, so `logs/` with `!logs/keep.log` still ignores the whole of `logs`. Ignore the folder's contents instead (for example `logs/*` and `!logs/keep.log`).

## Example

A `.dhbignore` for a home folder:

```
# Caches and thumbnails, anywhere
.cache/
.thumbnails/

# At the top of the home folder only
/.local/share/Trash/
/.npm
/.var/app
/Downloads
/tmp

# Virtual machine disk images, anywhere
*.vdi
*.qcow2

# Log files, except important ones
*.log
!important.log
```

## Checking what's ignored

Run a backup and read the "Ignored paths summary" at the end of the log, or look for `Ignoring:` lines. The size check before the backup also leaves ignored files out, so the total it prints is what will be backed up.
