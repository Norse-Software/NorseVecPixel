#!/usr/bin/env bash
# Tests install.sh and uninstall.sh against a temporary HOME (never the real one).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ID=no.norsesoftware.norsevecpixel
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
export HOME="$T/home"; mkdir -p "$HOME" "$T/rel"
unset XDG_DATA_HOME XDG_CONFIG_HOME XDG_DATA_DIRS
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "ok: $*"; }
touch "$T/rel/NorseVecpixel-26.11.1-alpha-x86_64.AppImage"
# The user already has a default for png; install must not steal it without --make-default.
mkdir -p "$HOME/.config" "$HOME/.local/share/applications"
printf "[Desktop Entry]\nType=Application\nName=Other\nExec=true %%f\nMimeType=image/png;\n" >"$HOME/.local/share/applications/other.desktop"
printf '[Default Applications]\nimage/png=other.desktop\n' >"$HOME/.config/mimeapps.list"

# no --releases and no default folder in the temporary HOME: refuses
if bash "$HERE/install.sh" >/dev/null 2>&1; then fail "install without a Releases folder should refuse"; fi
ok "refuses without --releases"

bash "$HERE/install.sh" --dry-run --releases "$T/rel" >/dev/null
[ ! -e "$HOME/.local/bin/norsevecpixel" ] || fail "dry-run wrote a file"
ok "dry-run writes nothing"

bash "$HERE/install.sh" --releases "$T/rel" >/dev/null
bash "$HERE/install.sh" --releases "$T/rel" >/dev/null   # idempotent
S="$HOME/.local/bin/norsevecpixel"
[ -x "$S" ] || fail "starter missing or not executable"
grep -q "$T/rel" "$S" || fail "starter does not point at the Releases folder"
ok "starter exists, executable, points at Releases"
# the starter really starts the newest AppImage
new="$T/rel/NorseVecpixel-0.0.2-x86_64.AppImage"
printf '#!/bin/sh\necho started "$@"\n' >"$new"; chmod +x "$new"
touch -d '+1 hour' "$new"
[ "$("$S" a.png)" = "started a.png" ] || fail "starter did not run the newest AppImage"
ok "starter runs the newest AppImage"

D="$HOME/.local/share/applications/$ID.desktop"
grep -q '^MimeType=.*image/png;' "$D" || fail "desktop file has no image/png"
grep -qF "Exec=\"$S\" %F" "$D" || fail "Exec not rewritten (quoted absolute path)"
grep -q "^TryExec=$S\$" "$D" || fail "TryExec not rewritten"
if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$D" || fail "desktop-file-validate"
  ok "desktop-file-validate clean"
else echo "skip: desktop-file-validate not installed"; fi
[ -f "$HOME/.local/share/icons/hicolor/256x256/apps/$ID.png" ] || fail "icon missing"
[ -f "$HOME/.local/share/mime/packages/$ID.xml" ] || fail "mime xml missing"
if command -v update-mime-database >/dev/null; then
  grep -q 'x-norsevecpixel-document:\*.nvp' "$HOME/.local/share/mime/globs2" || fail "mime database lacks *.nvp"
  ok "mime database knows *.nvp"
fi
grep -qx "image/png=other.desktop" "$HOME/.config/mimeapps.list" || fail "the existing png default was changed without --make-default"
if grep -q "$ID" "$HOME/.config/mimeapps.list"; then fail "mimeapps.list names us without --make-default"; fi
ok "default untouched without --make-default"
if ls "$T/rel" | grep -qv '^NorseVecpixel-'; then fail "Releases folder was written to"; fi
ok "Releases folder untouched"

bash "$HERE/install.sh" --releases "$T/rel" --make-default >/dev/null
grep -qx "image/png=$ID.desktop" "$HOME/.config/mimeapps.list" || fail "--make-default did not set the default (mimeapps.list)"
ok "--make-default sets the default"

out="$(bash "$HERE/uninstall.sh" --dry-run)"
case "$out" in *removed*|*cleaned*) fail "uninstall --dry-run claims a change: $out" ;; esac
[ -x "$S" ] || fail "uninstall --dry-run removed the starter"
ok "uninstall --dry-run only prints"
bash "$HERE/uninstall.sh" >/dev/null
bash "$HERE/uninstall.sh" >/dev/null   # idempotent
left="$(find "$HOME/.local" -type f \( -name 'norsevecpixel' -o -name "$ID.*" \) 2>/dev/null || true)"
[ -z "$left" ] || fail "uninstall left: $left"
if [ -f "$HOME/.config/mimeapps.list" ]; then
  if grep -q "$ID" "$HOME/.config/mimeapps.list"; then fail "mimeapps.list still names us"; fi
fi
ok "uninstall removed everything"

# ---------------------------------------------------------------------------------------------
# Hostile and unusual paths: spaces, quotes, $, backticks, | and & in HOME and the Releases folder.
# A path must never be run as code, and the desktop entry must still start the starter.
odd() {
  local base="$T/odd"; rm -rf "$base"; mkdir -p "$base"
  export HOME="$base/ho me \"q\" 'a' &amp \$x %u \\b"; mkdir -p "$HOME"
  local rel="$base/rel |& \$(touch $base/pwned) \`touch $base/pwned2\` \"x\" 'y' \\z"
  mkdir -p "$rel"
  local app="$rel/NorseVecpixel-1.0.0-x86_64.AppImage"
  printf '#!/bin/sh\necho started "$@"\n' >"$app"; chmod +x "$app"
  bash "$HERE/install.sh" --releases "$rel" >/dev/null || fail "install with an odd path failed"
  local s="$HOME/.local/bin/norsevecpixel"
  [ "$(NORSEVECPIXEL_RELEASES='' "$s" "a b.png" 2>/dev/null)" = "started a b.png" ] || fail "starter with an odd Releases path did not start the AppImage"
  [ ! -e "$base/pwned" ] && [ ! -e "$base/pwned2" ] || fail "a Releases path was run as code"
  ok "odd paths: starter runs, nothing in the path is run as code"
  local d="$HOME/.local/share/applications/$ID.desktop"
  grep -q '^Exec="' "$d" || fail "Exec with spaces is not quoted: $(grep '^Exec=' "$d")"
  if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$d" || fail "desktop-file-validate (odd HOME)"; fi
  # Unquote Exec= by the desktop entry rules and check that the program is the starter.
  local prog; prog="$(python3 -I "$HERE/../desktop_exec_program.py" "$d")"
  [ "$prog" = "$s" ] || fail "Exec= does not unquote to the starter: [$prog] vs [$s]"
  ok "odd paths: Exec= is quoted by the desktop entry rules"
  bash "$HERE/uninstall.sh" >/dev/null
  [ -z "$(find "$HOME/.local" \( -name norsevecpixel -o -name "$ID.*" \) 2>/dev/null)" ] || fail "uninstall left files under an odd HOME"
  ok "odd paths: uninstall cleans up"
}
odd

# --releases without a value, an empty or relative HOME: clear refusals.
if out="$(bash "$HERE/install.sh" --releases 2>&1)"; then fail "--releases without a value was accepted"; fi
case "$out" in *"--releases needs"*) ;; *) fail "--releases without a value gave no clear message: $out" ;; esac
ok "--releases without a value is refused clearly"
if HOME="" bash "$HERE/install.sh" --releases "$T/rel" >/dev/null 2>&1; then fail "install with an empty HOME"; fi
if HOME="relative/home" bash "$HERE/install.sh" --releases "$T/rel" >/dev/null 2>&1; then fail "install with a relative HOME"; fi
if HOME="" bash "$HERE/uninstall.sh" >/dev/null 2>&1; then fail "uninstall with an empty HOME"; fi
ok "empty or relative HOME is refused"

# XDG_DATA_HOME / XDG_CONFIG_HOME are honoured by install, --make-default and uninstall.
export HOME="$T/xdg/home"; mkdir -p "$HOME"
export XDG_DATA_HOME="$T/xdg/data dir" XDG_CONFIG_HOME="$T/xdg/config dir"
bash "$HERE/install.sh" --releases "$T/rel" --make-default >/dev/null
[ -f "$XDG_DATA_HOME/applications/$ID.desktop" ] || fail "desktop file not under XDG_DATA_HOME"
[ -f "$XDG_DATA_HOME/mime/packages/$ID.xml" ] || fail "mime xml not under XDG_DATA_HOME"
[ ! -e "$HOME/.local/share/applications/$ID.desktop" ] || fail "wrote ~/.local/share despite XDG_DATA_HOME"
grep -q "^image/png=$ID.desktop" "$XDG_CONFIG_HOME/mimeapps.list" || fail "--make-default did not write XDG_CONFIG_HOME/mimeapps.list"
grep -q "^image/svg+xml-compressed=$ID.desktop" "$XDG_CONFIG_HOME/mimeapps.list" || fail "--make-default skipped .svgz"
ok "XDG_DATA_HOME / XDG_CONFIG_HOME honoured, .svgz made default too"
bash "$HERE/uninstall.sh" >/dev/null
[ ! -e "$XDG_DATA_HOME/applications/$ID.desktop" ] || fail "uninstall left the desktop file under XDG_DATA_HOME"
if grep -q "$ID" "$XDG_CONFIG_HOME/mimeapps.list"; then fail "uninstall left lines in XDG_CONFIG_HOME/mimeapps.list"; fi
ok "uninstall cleans XDG_DATA_HOME and XDG_CONFIG_HOME"
unset XDG_DATA_HOME XDG_CONFIG_HOME

# mimeapps.list as desktops write it: ';' lists, several entries, a symlinked file.
export HOME="$T/lists/home"; mkdir -p "$HOME/.config" "$T/lists/dotfiles"
L="$T/lists/dotfiles/mimeapps.list"
{
  echo "[Default Applications]"
  echo "image/png=$ID.desktop;viewer.desktop;"
  echo "image/jpeg=$ID.desktop;"
  echo "image/webp=other.desktop;$ID.desktop;viewer.desktop;"
  echo "image/gif=viewer.desktop;"
  echo "[Added Associations]"
  echo "image/tiff=$ID.desktop;"
} >"$L"
ln -s "$L" "$HOME/.config/mimeapps.list"
out="$(bash "$HERE/uninstall.sh" --dry-run)"
case "$out" in *removed*|*cleaned*) fail "uninstall --dry-run claims a change: $out" ;; esac
grep -q "$ID" "$L" || fail "uninstall --dry-run changed mimeapps.list"
ok "uninstall --dry-run changes and claims nothing"
bash "$HERE/uninstall.sh" >/dev/null
[ -L "$HOME/.config/mimeapps.list" ] || fail "uninstall replaced the symlinked mimeapps.list"
if grep -q "$ID" "$L"; then fail "mimeapps.list still names us: $(cat "$L")"; fi
grep -qx "image/png=viewer.desktop;" "$L" || fail "png list not kept: $(cat "$L")"
grep -qx "image/webp=other.desktop;viewer.desktop;" "$L" || fail "webp list not kept"
grep -qx "image/gif=viewer.desktop;" "$L" || fail "unrelated line changed"
if grep -q "^image/jpeg=" "$L"; then fail "an emptied line was kept"; fi
grep -qx "\[Added Associations\]" "$L" || fail "group header lost"
ok "mimeapps.list ';' lists cleaned, symlink kept"

# The starter: FUSE 2 needs libfuse.so.2, a usable /dev/fuse and fusermount; else extract-and-run.
export HOME="$T/fuse/home"; mkdir -p "$HOME" "$T/fuse/rel" "$T/fuse/path"
A="$T/fuse/rel/NorseVecpixel-1.0.0-x86_64.AppImage"
printf '#!/bin/sh\necho "AE=${APPIMAGE_EXTRACT_AND_RUN:-}"\n' >"$A"; chmod +x "$A"
bash "$HERE/install.sh" --releases "$T/fuse/rel" >/dev/null
S="$HOME/.local/bin/norsevecpixel"; BASH_BIN="$(command -v bash)"
touch "$T/fuse/libfuse.so.2"; printf '#!/bin/sh\n' >"$T/fuse/path/fusermount"; chmod +x "$T/fuse/path/fusermount"
start() { env -i HOME="$HOME" PATH="$T/fuse/path" NVP_LAUNCHER_TEST_FUSE_LIB="$T/fuse/libfuse.so.2" "$@" "$BASH_BIN" "$S" 2>"$T/fuse/err"; }
[ "$(start NVP_LAUNCHER_TEST_FUSE_DEV=/dev/null)" = "AE=" ] || fail "with FUSE present the starter still unpacks"
[ "$(start NVP_LAUNCHER_TEST_FUSE_DEV="$T/fuse/no-such-device")" = "AE=1" ] || fail "missing /dev/fuse not detected"
grep -qi "fuse" "$T/fuse/err" || fail "no message about the missing FUSE"
rm "$T/fuse/path/fusermount"
[ "$(start NVP_LAUNCHER_TEST_FUSE_DEV=/dev/null)" = "AE=1" ] || fail "missing fusermount not detected"
printf '#!/bin/sh\n' >"$T/fuse/path/fusermount"; chmod +x "$T/fuse/path/fusermount"
[ "$(start NVP_LAUNCHER_TEST_FUSE_DEV=/dev/null NVP_LAUNCHER_TEST_FUSE_LIB="$T/fuse/none")" = "AE=1" ] || fail "missing libfuse.so.2 not detected"
[ "$(start NVP_LAUNCHER_TEST_FUSE_DEV=/dev/null APPIMAGE_EXTRACT_AND_RUN=1)" = "AE=1" ] || fail "an APPIMAGE_EXTRACT_AND_RUN the user set was dropped"
ok "starter: libfuse.so.2, /dev/fuse and fusermount checked, extract-and-run otherwise"
chmod -x "$A"
if start NVP_LAUNCHER_TEST_FUSE_DEV=/dev/null >/dev/null; then fail "a non-executable AppImage was started"; fi
grep -q "chmod +x" "$T/fuse/err" || fail "no advice for a non-executable AppImage: $(cat "$T/fuse/err")"
ok "starter explains a non-executable AppImage"
echo "all passed"
