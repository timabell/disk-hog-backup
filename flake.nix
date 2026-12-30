{
  description = "disk-hog-backup - back up to external disk, making best use of the available space (prebuilt binary from GitHub releases)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      version = "0.11.1";

      assets = {
        x86_64-linux = {
          name = "disk-hog-backup-linux-x86_64.tar.gz";
          sha256 = "497e5b4500e75e014bb6b8eb8644f8098053fcdb84210052d2c36a8e25ef0bce";
        };
      };

      systems = builtins.attrNames assets;
      forAllSystems = nixpkgs.lib.genAttrs systems;

      mkPackage = system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          asset = assets.${system};
        in
        pkgs.stdenvNoCC.mkDerivation {
          pname = "disk-hog-backup";
          inherit version;

          src = pkgs.fetchurl {
            url = "https://github.com/timabell/disk-hog-backup/releases/download/v${version}/${asset.name}";
            sha256 = asset.sha256;
          };

          dontUnpack = true;

          installPhase = ''
            runHook preInstall
            mkdir -p $out/bin
            tar -xzf $src -C $out/bin disk-hog-backup
            chmod +x $out/bin/disk-hog-backup
            runHook postInstall
          '';

          meta = with pkgs.lib; {
            description = "Back up to external disk, making best use of the available space - CLI tool";
            homepage = "https://github.com/timabell/disk-hog-backup";
            license = licenses.agpl3Only;
            platforms = systems;
            mainProgram = "disk-hog-backup";
          };
        };
    in
    {
      packages = forAllSystems (system: {
        default = mkPackage system;
        disk-hog-backup = mkPackage system;
      });

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${mkPackage system}/bin/disk-hog-backup";
        };
      });
    };
}
