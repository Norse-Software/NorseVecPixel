#!/usr/bin/env bash
# Builds a .deb from an already built release binary. Needs dpkg-deb. Untested (dpkg-deb was not available).
# Usage: packaging/deb/build-deb.sh <path to norsevecpixel binary> <out dir> [arch]
set -euo pipefail
bin=${1:?binary}; out=${2:?out dir}; arch=${3:-amd64}
maint=${NVP_MAINTAINER:?set NVP_MAINTAINER to "Name <address>"}
root=$(cd "$(dirname "$0")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1 | tr '-' '~')
stage=$(mktemp -d); trap 'rm -rf "$stage"' EXIT
install -Dm755 "$bin" "$stage/usr/bin/norsevecpixel"
grep -v '^#' "$root/packaging/files.txt" | while read -r src dst; do
  [ -n "$src" ] || continue
  install -Dm644 "$root/$src" "$stage/usr/$dst"
done
gzip -9n "$stage/usr/share/man/man1/norsevecpixel.1"
mkdir -p "$stage/DEBIAN" "$out"
cat > "$stage/DEBIAN/control" <<CTL
Package: norsevecpixel
Version: $version
Section: graphics
Priority: optional
Architecture: $arch
Maintainer: $maint
Depends: libc6 (>= 2.35), libfontconfig1, libvulkan1
Recommends: mesa-vulkan-drivers | nvidia-vulkan-icd, xdg-desktop-portal, libxkbcommon0, libwayland-client0
Description: Modular graphics editor (vector, pixel, layout)
 GPU-accelerated editor with Vector, Pixel and Layout personas.
CTL
dpkg-deb --build --root-owner-group "$stage" "$out/norsevecpixel_${version}_${arch}.deb"
