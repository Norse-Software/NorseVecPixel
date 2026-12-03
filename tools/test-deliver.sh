#!/usr/bin/env bash
# Tests deliver-appimage.sh without a build: dummy AppImage, temporary DIST_DIR and NVP_RELEASES_DIR.
set -u
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
deliver=$here/deliver-appimage.sh
name=NorseVecpixel
ver=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' "$here/../Cargo.toml" | head -n1)
[ -n "$ver" ] || ver=$(grep -m1 '^version' "$here/../Cargo.toml" | sed 's/.*"\(.*\)"/\1/')
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
fail=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fail=1; }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }
head -c 1048576 /dev/urandom > "$t/in.AppImage"
mkdir "$t/rel"; echo old > "$t/rel/$name-0.0.0-x86_64.AppImage"
export DIST_DIR=$t/dist NVP_RELEASES_DIR=$t/rel
f=$name-$ver-x86_64.AppImage

out=$("$deliver" "$t/in.AppImage" "$name" 2>&1); rc=$?
check "exit 0" "[ $rc = 0 ]"
check "dist copy identical" "cmp -s '$t/in.AppImage' '$t/dist/$f'"
check "releases copy identical" "cmp -s '$t/in.AppImage' '$t/rel/$f'"
check "name has the version ($f)" "[ -f '$t/dist/$f' ]"
check "older file untouched" "[ \"\$(cat '$t/rel/$name-0.0.0-x86_64.AppImage')\" = old ]"
check "no .part left" "[ -z \"\$(find '$t' -name '*.part')\" ]"
check "prints sha256" "echo \"\$out\" | grep -q \"$(sha256sum "$t/in.AppImage" | cut -d' ' -f1)\""
check "copy is executable" "[ -x '$t/rel/$f' ]"

head -c 1048576 /dev/urandom > "$t/in.AppImage"
"$deliver" "$t/in.AppImage" "$name" >/dev/null 2>&1; rc=$?
check "second run exit 0" "[ $rc = 0 ]"
check "second run replaced dist" "cmp -s '$t/in.AppImage' '$t/dist/$f'"
check "second run replaced releases" "cmp -s '$t/in.AppImage' '$t/rel/$f'"
check "second run: still one file per place" "[ \$(ls '$t/rel' | wc -l) = 2 ] && [ \$(ls -A '$t/dist' | wc -l) = 1 ]"

rm -rf "$t/dist"; export NVP_RELEASES_DIR=$t/missing
out=$("$deliver" "$t/in.AppImage" "$name" 2>&1); rc=$?
check "missing Releases: WARNING" "echo \"\$out\" | grep -q '^WARNING'"
check "missing Releases: exit 0, dist copy exists" "[ $rc = 0 ] && cmp -s '$t/in.AppImage' '$t/dist/$f'"
check "missing Releases: not created" "[ ! -e '$t/missing' ]"
check "no .part left (2)" "[ -z \"\$(find '$t' -name '*.part')\" ]"

export DIST_DIR=/proc/nope NVP_RELEASES_DIR=$t/missing
"$deliver" "$t/in.AppImage" "$name" >/dev/null 2>&1; rc=$?
check "dist and Releases both fail: non-zero" "[ $rc != 0 ]"

unset NVP_RELEASES_DIR; export DIST_DIR=$t/dist2
out=$("$deliver" "$t/in.AppImage" "$name" 2>&1); rc=$?
check "no NVP_RELEASES_DIR: exit 0, dist copy only, no warning" "[ $rc = 0 ] && [ -f '$t/dist2/$f' ] && ! echo \"\$out\" | grep -q WARNING"
[ "$fail" = 0 ] && echo "ALL OK" || { echo "SOME FAILED"; exit 1; }
