# Development

## Build, Test, and Lint

```bash
cargo build              # Build the project
cargo test               # Run all tests
cargo test <test_name>   # Run a single test
./lint.sh                # Run all linting (fmt, clippy, license check, yamllint)
cargo run --bin disk-hog-backup -- --source <dir> --destination <dir>      # Run the plain CLI
cargo run -- --source <dir> --destination <dir>                          # Run the TUI (the default)
cargo run -p disk-hog-backup-desktop                                        # Run the desktop app (needs the webview libraries, below)
```

## Testing Approach

Tests are outside-in (end-to-end) using `assert_cmd` to run the binary. Tests use `tempfile` for temporary directories. Tests are grouped by topic in `crates/cli/tests/*.rs`, with shared helpers in `crates/cli/tests/common/mod.rs`; the TUI and desktop app have a few of their own in `crates/tui/tests/` and `crates/desktop/tests/`.

## The desktop app

`crates/desktop` is a [Dioxus](https://dioxuslabs.com/) app drawn in the system's webview, so it needs that webview's libraries to build. It's left out of the workspace's `default-members`, so `cargo build` and `cargo test` don't need them; build, run and test it with `-p disk-hog-backup-desktop` (or `--workspace`). `./clippy-harsh.sh` (and so `./lint.sh`) lints every crate, so it needs them too.

On Debian and Ubuntu:

```bash
sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev libxdo-dev libssl-dev
```

With Nix, `shell.nix` has them, and puts them on `LD_LIBRARY_PATH` so the app runs on NixOS. It also has the lint tools `./lint.sh` and CI use (cargo-deny, cargo-machete and yamllint). With [direnv](https://direnv.net/), `.envrc` loads it whenever you `cd` into the repo: run `direnv allow` once to trust it. Without direnv, run `nix-shell`. Rust itself still comes from rustup at the version in `.tool-versions`.

Its tests don't open a window: they run real backups through its frontend and apply the updates to the window's model, and render its components to HTML with `dioxus-ssr`.

For background on this testing philosophy, see: https://0x5.uk/2024/03/27/why-do-automated-tests-matter/

## Commit Message Prefixes

From `.github/cliff.toml`, these prefixes trigger automatic releases:

- `security:` - Security fixes
- `feat:` - New features
- `fix:` - Bug fixes
- `perf:` - Performance improvements
- `chore:` - Maintenance tasks
- `refactor:` - Code refactoring
- `doc:` - Documentation changes

Commits without these prefixes will not trigger a release.

## Release Process

Releases are fully automatic when pushing to main:

1. CI runs on every push to main
2. Pipeline checks if commits contain release-worthy prefixes (above)
3. If release-worthy commits exist:
   - Calculates next version using git-cliff
   - Rebuilds with version embedded in binary
   - Creates git tag
   - Publishes GitHub release with artifacts
4. If no release-worthy commits: just runs CI, no release

### Version Bumping

By default, releases increment the patch version (e.g., 0.5.1 -> 0.5.2).

To bump minor or major version, add a footer to your commit message:

```
feat: Add new backup compression feature

Implements gzip compression for backup files.

bump: minor
```

Valid footers:
- `bump: minor` - e.g., 0.5.2 -> 0.6.0
- `bump: major` - e.g., 0.5.2 -> 1.0.0

### Preview Release Notes

```bash
./release-notes.sh --preview  # Preview what next release notes will look like
./release-notes.sh            # View latest release notes
```

## Code Design

The workspace has four crates: `crates/core` is the backup engine, which never prints and is driven through a `Frontend` it sends events to; `crates/cli` is the plain CLI and the parts the frontends share; `crates/tui` is the terminal dashboard; `crates/desktop` is the desktop app. See [AGENTS.md](../../AGENTS.md) for what's where.

* [A tour of the code](../../.tours/disk-hog-backup.tour), for the [CodeTour](https://marketplace.visualstudio.com/items?itemName=vsls-contrib.codetour) extension: from running a backup to the finished set, the three frontends, and building on every platform. Its steps are anchored to line numbers, so move them when the code they point at moves.
* [Outside-in-tests](https://pod.0x5.uk/25)
* [Architecture Decision Records (ADRs)](../adr/)
* [Threading Architecture](threading.md) - How each file is copied, on one thread
