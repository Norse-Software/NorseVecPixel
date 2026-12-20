# Outline only: untested (no Nix on the machine where this was written). Build from the repository root: nix build ./packaging/nix
{
  description = "Norse Vecpixel";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
    in {
      packages.${system}.default = pkgs.rustPlatform.buildRustPackage {
        pname = "norsevecpixel";
        version = "26.12.4-alpha";
        src = ../..;
        cargoLock.lockFile = ../../Cargo.lock;
        cargoBuildFlags = [ "-p" "nvp-app" ];
        doCheck = false;
        nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
        buildInputs = [ pkgs.fontconfig pkgs.libxkbcommon pkgs.wayland pkgs.vulkan-loader ];
        postInstall = ''
          install -Dm644 assets/no.norsesoftware.norsevecpixel.desktop $out/share/applications/no.norsesoftware.norsevecpixel.desktop
          install -Dm644 assets/no.norsesoftware.norsevecpixel.metainfo.xml $out/share/metainfo/no.norsesoftware.norsevecpixel.metainfo.xml
          install -Dm644 assets/no.norsesoftware.norsevecpixel.mime.xml $out/share/mime/packages/no.norsesoftware.norsevecpixel.xml
          install -Dm644 assets/icon/norsevecpixel.png $out/share/icons/hicolor/256x256/apps/no.norsesoftware.norsevecpixel.png
          install -Dm644 assets/icons/own/app.svg $out/share/icons/hicolor/scalable/apps/no.norsesoftware.norsevecpixel.svg
          install -Dm644 packaging/man/norsevecpixel.1 $out/share/man/man1/norsevecpixel.1
          install -Dm644 LICENSE $out/share/licenses/norsevecpixel/LICENSE
          install -Dm644 assets/THIRD_PARTY_NOTICES.txt $out/share/doc/norsevecpixel/THIRD_PARTY_NOTICES.txt
          wrapProgram $out/bin/norsevecpixel --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath [ pkgs.vulkan-loader pkgs.wayland pkgs.libxkbcommon ]}
        '';
      };
    };
}
