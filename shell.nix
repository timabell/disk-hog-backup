# Tools for developing disk-hog-backup, loaded by direnv (.envrc) or
# `nix-shell`. Rust itself comes from rustup, at the version in
# .tool-versions (via mise or asdf), so it's not pinned here too.
{ pkgs ? import <nixpkgs> { } }:

pkgs.mkShell {
  # What ./lint.sh runs besides fmt and clippy
  packages = with pkgs; [
    cargo-deny
    cargo-machete
    yamllint
  ];
}
