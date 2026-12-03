#!/usr/bin/env bash
# Delivers a finished AppImage: a copy in <project>/dist/ and, when NVP_RELEASES_DIR is set, a second
# copy in that folder. Both copies are named <Name>-<version>-<arch>.AppImage (version from
# [workspace.package] in Cargo.toml), so a rebuild of the same version replaces the same file and a new
# version never overwrites an older file.
#
#   tools/deliver-appimage.sh <appimage-file> <Name>
#
# Environment: DIST_DIR (default <project>/dist), NVP_RELEASES_DIR (optional second folder; without it
# only dist/ is written), ARCH (default x86_64). A missing NVP_RELEASES_DIR folder is a WARNING (it is
# never created); the exit code is non-zero only when the dist copy failed. Each copy goes through a
# hidden .part file in the same folder, then mv.
set -u
src=${1:?usage: $0 <appimage-file> <Name>}
name=${2:?usage: $0 <appimage-file> <Name>}
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
dist=${DIST_DIR:-$root/dist}
releases=${NVP_RELEASES_DIR:-}
arch=${ARCH:-x86_64}
ver=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' "$root/Cargo.toml" | head -n1)
[ -n "$ver" ] || ver=$(grep -m1 '^version' "$root/Cargo.toml" | sed 's/.*"\(.*\)"/\1/')
[ -n "$ver" ] || { echo "ERROR: cannot read the version from $root/Cargo.toml" >&2; exit 1; }
[ -f "$src" ] || { echo "ERROR: $src is not a file" >&2; exit 1; }
final=$name-$ver-$arch.AppImage

put() { # put <folder>: copy via .part, mv into place; 0 = delivered
    local d=$1 tmp="$1/.$final.part"
    if [ -e "$d/$final" ] && [ "$d/$final" -ef "$src" ]; then echo "$d/$final"; return 0; fi
    if cp -f -- "$src" "$tmp" && chmod +x "$tmp" && mv -f -- "$tmp" "$d/$final"; then
        echo "$d/$final"; return 0
    fi
    rm -f -- "$tmp"; return 1
}

dist_ok=0
if mkdir -p "$dist" && put "$dist"; then dist_ok=1; else echo "ERROR: could not copy to $dist" >&2; fi
if [ -z "$releases" ]; then
    :
elif [ -d "$releases" ]; then
    put "$releases" || echo "WARNING: could not copy to $releases" >&2
else
    echo "WARNING: $releases does not exist: the AppImage was not copied there (not created)" >&2
fi
sha256sum -- "$src" | sed "s|  .*|  $final|"
[ "$dist_ok" = 1 ]
