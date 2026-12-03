#!/usr/bin/env bash
# Installs (idempotent) Norse Vecpixel in the user's desktop, for this user only:
#   ~/.local/bin/norsevecpixel                     starter that runs the NEWEST AppImage in the Releases folder
#   $XDG_DATA_HOME/applications/<id>.desktop       entry for the app launcher and "Open with"
#   $XDG_DATA_HOME/icons/hicolor/*/apps/<id>.*     icons
#   $XDG_DATA_HOME/mime/packages/<id>.xml          the .nvp document type
# ($XDG_DATA_HOME defaults to ~/.local/share.) Nothing is ever written to the Releases folder. The
# default application for file types is NOT changed unless --make-default is given (then xdg-mime
# writes $XDG_CONFIG_HOME/mimeapps.list, default ~/.config/mimeapps.list).
#
#   install.sh [--releases DIR] [--make-default] [--dry-run]
#     --releases DIR   folder with NorseVecpixel-*.AppImage (default: $NORSEVECPIXEL_RELEASES if set)
#     --make-default   also make Norse Vecpixel the default for png, jpeg, webp, tiff, svg, svgz, psd, exr, hdr, ora, kra, nvp
#     --dry-run        print what would be done, change nothing
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname "$(dirname "$HERE")")"
# A delivered copy of this folder carries the files it installs in ./bundle (same layout as the repository).
if [ -d "$HERE/bundle" ]; then ROOT="$HERE/bundle"; fi
ID=no.norsesoftware.norsevecpixel
DEFAULT_RELEASES="${NORSEVECPIXEL_RELEASES:-}"
DRY=0; MAKE_DEFAULT=0; RELEASES=""
die() { echo "install.sh: $1" >&2; exit "${2:-1}"; }
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY=1 ;;
    --make-default) MAKE_DEFAULT=1 ;;
    --releases)
      [ $# -ge 2 ] && [ -n "$2" ] || die "--releases needs a folder: install.sh --releases DIR" 2
      shift; RELEASES="$1" ;;
    --releases=*) RELEASES="${1#--releases=}"; [ -n "$RELEASES" ] || die "--releases needs a folder" 2 ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown option: $1" 2 ;;
  esac
  shift
done

# HOME must be a real absolute folder, or everything below would land in / or the current folder.
case "${HOME:-}" in /*) ;; *) die "HOME is empty or not an absolute path" 2 ;; esac
[ -d "$HOME" ] || die "HOME ($HOME) is not a folder" 2
# XDG base directories: a relative value must be ignored (XDG Base Directory Specification).
DATA_HOME="$HOME/.local/share"; case "${XDG_DATA_HOME:-}" in /*) DATA_HOME="$XDG_DATA_HOME" ;; esac
CONFIG_HOME="$HOME/.config"; case "${XDG_CONFIG_HOME:-}" in /*) CONFIG_HOME="$XDG_CONFIG_HOME" ;; esac

if [ -z "$RELEASES" ]; then
  if [ -n "$DEFAULT_RELEASES" ] && [ -d "$DEFAULT_RELEASES" ]; then RELEASES="$DEFAULT_RELEASES"
  else die "give the folder with the AppImages: install.sh --releases DIR" 2; fi
fi
case "$RELEASES" in /*) ;; *) RELEASES="$PWD/$RELEASES" ;; esac
if [ "$MAKE_DEFAULT" = 1 ] && ! command -v xdg-mime >/dev/null 2>&1; then
  die "--make-default needs xdg-mime (package xdg-utils); nothing was changed"
fi

BIN="$HOME/.local/bin"; APPS="$DATA_HOME/applications"
ICONS="$DATA_HOME/icons/hicolor"; MIME="$DATA_HOME/mime"
run() { if [ "$DRY" = 1 ]; then echo "[dry-run] $*"; else "$@"; fi; }
say() { if [ "$DRY" = 1 ]; then echo "[dry-run] $*"; else echo "$*"; fi; }

# Writes stdin to $1 through a temporary file in the same folder, then renames it into place:
# readers never see half a file, and an existing symlink at $1 is replaced, not followed.
write_atomic() {
  local dest="$1" mode="$2" tmp
  tmp="$(mktemp "$(dirname "$dest")/.$(basename "$dest").XXXXXX")"
  if ! cat >"$tmp" || ! chmod "$mode" "$tmp" || ! mv -f "$tmp" "$dest"; then
    rm -f "$tmp"; die "could not write $dest"
  fi
}
copy_atomic() { write_atomic "$2" 644 <"$1"; }

# A value for an Exec= key (XDG Desktop Entry Specification, "The Exec key"): the program path in
# double quotes with ", `, $ and \ escaped by a backslash, % doubled; then the general string
# escaping of the file format doubles every backslash once more.
desktop_exec_arg() {
  local s="$1"
  s="${s//\\/\\\\}"; s="${s//\"/\\\"}"; s="${s//\`/\\\`}"; s="${s//\$/\\\$}"; s="${s//%/%%}"
  s="\"$s\""
  printf '%s' "${s//\\/\\\\}"
}
# A plain string value (TryExec=): only the backslash escaping of the file format.
desktop_string() { local s="$1"; printf '%s' "${s//\\/\\\\}"; }

for f in "assets/$ID.desktop" "assets/$ID.mime.xml" assets/icon/norsevecpixel.png tools/integration/launcher.sh.in; do
  [ -f "$ROOT/$f" ] || die "missing in the repository: $f"
done
case "$BIN$RELEASES" in
  *$'\n'*|*$'\r'*|*$'\t'*) die "the paths must not contain line breaks or tabs" 2 ;;
esac
[ -d "$RELEASES" ] || echo "note: $RELEASES does not exist (yet); the starter will say so when it is run"

run mkdir -p "$BIN" "$APPS" "$MIME/packages" "$ICONS/256x256/apps" "$ICONS/scalable/apps"

say "starter $BIN/norsevecpixel (runs the newest NorseVecpixel-*.AppImage in $RELEASES)"
if [ "$DRY" = 0 ]; then
  # The folder goes in as one bash-quoted word (printf %q): never parsed by sed, never run as code.
  marker_seen=0
  while IFS= read -r line || [ -n "$line" ]; do
    if [ "$line" = "DEFAULT_RELEASES=@RELEASES@" ]; then
      printf 'DEFAULT_RELEASES=%q\n' "$RELEASES"; marker_seen=1
    else
      printf '%s\n' "$line"
    fi
  done <"$ROOT/tools/integration/launcher.sh.in" >"$BIN/.norsevecpixel.new"
  [ "$marker_seen" = 1 ] || { rm -f "$BIN/.norsevecpixel.new"; die "launcher.sh.in has no DEFAULT_RELEASES=@RELEASES@ line"; }
  write_atomic "$BIN/norsevecpixel" 755 <"$BIN/.norsevecpixel.new"
  rm -f "$BIN/.norsevecpixel.new"
fi

say "desktop entry $APPS/$ID.desktop (Exec=$BIN/norsevecpixel)"
if [ "$DRY" = 0 ]; then
  # Absolute paths: the launcher does not necessarily have ~/.local/bin in PATH.
  exec_arg="$(desktop_exec_arg "$BIN/norsevecpixel")"
  try_exec="$(desktop_string "$BIN/norsevecpixel")"
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "Exec=norsevecpixel "*) printf 'Exec=%s %s\n' "$exec_arg" "${line#Exec=norsevecpixel }" ;;
      "TryExec=norsevecpixel") printf 'TryExec=%s\n' "$try_exec" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done <"$ROOT/assets/$ID.desktop" | write_atomic "$APPS/$ID.desktop" 644
fi

say "icons $ICONS/256x256/apps/$ID.png and $ICONS/scalable/apps/$ID.svg"
run copy_atomic "$ROOT/assets/icon/norsevecpixel.png" "$ICONS/256x256/apps/$ID.png"
if [ -f "$ROOT/assets/icons/own/app.svg" ]; then run copy_atomic "$ROOT/assets/icons/own/app.svg" "$ICONS/scalable/apps/$ID.svg"; fi

say "mime type $MIME/packages/$ID.xml (application/x-norsevecpixel-document, *.nvp)"
run copy_atomic "$ROOT/assets/$ID.mime.xml" "$MIME/packages/$ID.xml"

if [ "$DRY" = 0 ]; then
  if command -v update-mime-database >/dev/null; then update-mime-database "$MIME" || true; fi
  if command -v update-desktop-database >/dev/null; then update-desktop-database "$APPS" || true; fi
  if command -v gtk-update-icon-cache >/dev/null; then gtk-update-icon-cache -q -t -f "$ICONS" || true; fi
  # KDE file managers (Dolphin) read their own cache; without a rebuild they keep the old file types.
  if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
  elif command -v kbuildsycoca5 >/dev/null; then kbuildsycoca5 --noincremental >/dev/null 2>&1 || true; fi
  if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$APPS/$ID.desktop" || true; fi
else
  echo "[dry-run] update-mime-database, update-desktop-database, gtk-update-icon-cache, kbuildsycoca6 (when available)"
fi

if [ "$MAKE_DEFAULT" = 1 ]; then
  run mkdir -p "$CONFIG_HOME"
  types="image/png image/jpeg image/webp image/tiff image/svg+xml image/svg+xml-compressed image/vnd.adobe.photoshop image/x-exr image/vnd.radiance image/openraster application/x-krita application/x-norsevecpixel-document"
  for t in $types; do
    say "default application for $t -> $ID.desktop"
    run env XDG_CONFIG_HOME="$CONFIG_HOME" xdg-mime default "$ID.desktop" "$t"
  done
  say "these defaults are in $CONFIG_HOME/mimeapps.list (uninstall.sh removes them again)"
else
  say "registered as a handler only; the current default applications are untouched (use --make-default to change them)"
fi
say "done"
