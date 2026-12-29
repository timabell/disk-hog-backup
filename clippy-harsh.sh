#!/bin/sh
# run clippy the same way as github actions, on every crate including the
# desktop app, which needs the webview's libraries (see shell.nix)
cargo clippy --workspace --all-targets --all-features -- -D warnings
