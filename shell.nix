# Libraries and tools for developing disk-hog-backup, loaded by direnv
# (.envrc) or `nix-shell`. Rust itself comes from rustup, at the version in
# .tool-versions (via mise or asdf), so it's not pinned here too.
{ pkgs ? import <nixpkgs> { } }:

let
  # The desktop app's webview (Dioxus desktop on WebKitGTK), needed to build
  # it and, on NixOS, found at run time through LD_LIBRARY_PATH
  desktopLibs = with pkgs; [
    gtk3
    cairo
    gdk-pixbuf
    webkitgtk_4_1
    libsoup_3
    glib
    openssl # dioxus-desktop's devtools connection
    xdotool # libxdo, for the menu's keyboard shortcuts
  ];
in
pkgs.mkShell {
  nativeBuildInputs = [ pkgs.pkg-config ];
  buildInputs = desktopLibs;

  # What ./lint.sh runs besides fmt and clippy
  packages = with pkgs; [
    cargo-deny
    cargo-machete
    yamllint
  ];

  shellHook = ''
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath desktopLibs}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    # GTK's settings schemas, for the folder chooser
    export XDG_DATA_DIRS="${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
  '';
}
