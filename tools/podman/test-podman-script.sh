#!/usr/bin/env bash
# Tests tools/podman/build-appimage.sh without a build: uses --dry-run and checks the commands.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
s=$here/build-appimage.sh
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
export NVP_CACHE=/tmp/nvp-dry-cache APPIMAGETOOL=/bin/true
out=$(CARGO_BUILD_JOBS=3 bash "$s" --dry-run 2>&1)
has() { if grep -q -e "$1" <<<"$out"; then ok "$2"; else bad "$2"; fi; }
has 'podman build -t norsevecpixel-build:ubuntu22.04' "builds the image"
has 'userns=keep-id' "keeps file ownership"
has 'CARGO_BUILD_JOBS=3' "passes the job count"
has 'CARGO_TARGET_DIR=/cache/target' "target dir in the cache"
has '/tmp/nvp-dry-cache:/cache' "cache outside the repo"
has 'cargo.*xtask.*appimage.*no-deliver' "builds with xtask without delivering"
if grep -q 'deliver-appimage' <<<"$out"; then bad "no delivery without --deliver"; else ok "no delivery by default"; fi
if grep -q ':/src/target' <<<"$out"; then bad "repo target/ not mounted"; else ok "repo target/ not used"; fi
has 'appstreamcli validate --no-net' "validates the metainfo after the build"
if grep -q 'appstream' "$here/Containerfile"; then ok "image has appstream"; else bad "image has appstream"; fi
if grep -q 'check_metainfo "\$sq"' "$s" && ! grep -A25 '^check_metainfo' "$s" | grep -q 'rc=1'; then ok "metainfo check only warns"; else bad "metainfo check only warns"; fi
out=$(bash "$s" --dry-run --deliver --no-cache 2>&1)
has 'deliver-appimage.sh' "--deliver delivers on the host"
has 'no-cache' "--no-cache reaches podman build"
out=$(bash "$s" --dry-run --shell 2>&1)
has 'podman run -it' "--shell is interactive"
out=$(bash "$s" --dry-run --check 2>&1)
has 'DT_NEEDED allowlist' "the check lists the DT_NEEDED allowlist"
# DT_NEEDED: an ELF that needs only libc passes, one that needs more fails and names the library.
if command -v readelf >/dev/null; then
  if bash "$s" --check-needed=/usr/bin/true >/dev/null 2>&1; then ok "libc-only ELF passes the DT_NEEDED check"; else bad "libc-only ELF passes the DT_NEEDED check"; fi
  more=""
  for c in /usr/bin/curl /usr/bin/xmllint /usr/bin/ssh /usr/bin/git; do
    if [ -f "$c" ] && readelf -d "$c" | grep -q 'NEEDED.*lib\(curl\|xml2\|crypto\|z\|pcre2\)'; then more=$c; break; fi
  done
  if [ -n "$more" ]; then
    if msg=$(bash "$s" --check-needed="$more" 2>&1); then bad "an ELF with other libraries fails the DT_NEEDED check ($more)"
    elif grep -q 'outside the allowlist' <<<"$msg"; then ok "an ELF with other libraries fails the DT_NEEDED check"
    else bad "DT_NEEDED failure names the libraries: $msg"; fi
  else echo "skip: no ELF with extra libraries found"; fi
else echo "skip: readelf not installed"; fi
# A failed extraction must not leave the temporary folder behind (trap on EXIT).
if grep -q "trap '\[ -z \"\$check_tmp\" \] || rm -rf \"\$check_tmp\"' EXIT" "$s"; then ok "extraction folder removed on any exit"; else bad "extraction folder removed on any exit"; fi
dist=$here/../../dist
if [ ! -e "$dist/NorseVecpixel-x86_64.AppImage" ]; then
  priv=$(mktemp -d); made_dist=0
  [ -d "$dist" ] || { mkdir "$dist"; made_dist=1; }
  printf '#!/bin/sh\nexit 3\n' >"$dist/NorseVecpixel-x86_64.AppImage"; chmod +x "$dist/NorseVecpixel-x86_64.AppImage"
  if TMPDIR=$priv bash "$s" --check >/dev/null 2>&1; then bad "--check of a broken AppImage fails"; else ok "--check of a broken AppImage fails"; fi
  rm -f "$dist/NorseVecpixel-x86_64.AppImage"; [ "$made_dist" = 0 ] || rmdir "$dist"
  if [ -z "$(ls -A "$priv")" ]; then ok "no temporary folder left after a failed check"; else bad "no temporary folder left after a failed check"; fi
  rm -rf "$priv"
else echo "skip: dist/NorseVecpixel-x86_64.AppImage exists, failed-check cleanup not tried"; fi
if bash "$s" --bogus >/dev/null 2>&1; then bad "unknown option refused"; else ok "unknown option refused"; fi
if bash "$s" --help | grep -q -e '--deliver'; then ok "help text"; else bad "help text"; fi
if [ $fail = 0 ]; then echo "all passed"; fi
exit $fail
