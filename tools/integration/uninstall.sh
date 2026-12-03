#!/usr/bin/env bash
# Removes what tools/integration/install.sh installed (~/.local/bin/norsevecpixel and the files under
# $XDG_DATA_HOME, default ~/.local/share), plus our entries in mimeapps.list ($XDG_CONFIG_HOME,
# default ~/.config). Other applications' entries in mimeapps.list are kept. Never touches the
# Releases folder.
#   uninstall.sh [--dry-run]
set -euo pipefail
DRY=0
case "${1:-}" in
  "") ;;
  --dry-run) DRY=1 ;;
  *) echo "usage: uninstall.sh [--dry-run]" >&2; exit 2 ;;
esac
case "${HOME:-}" in /*) ;; *) echo "uninstall.sh: HOME is empty or not an absolute path" >&2; exit 2 ;; esac
[ -d "$HOME" ] || { echo "uninstall.sh: HOME ($HOME) is not a folder" >&2; exit 2; }
DATA_HOME="$HOME/.local/share"; case "${XDG_DATA_HOME:-}" in /*) DATA_HOME="$XDG_DATA_HOME" ;; esac
CONFIG_HOME="$HOME/.config"; case "${XDG_CONFIG_HOME:-}" in /*) CONFIG_HOME="$XDG_CONFIG_HOME" ;; esac
ID=no.norsesoftware.norsevecpixel
BIN="$HOME/.local/bin"; APPS="$DATA_HOME/applications"
ICONS="$DATA_HOME/icons/hicolor"; MIME="$DATA_HOME/mime"

for f in "$BIN/norsevecpixel" "$APPS/$ID.desktop" "$ICONS/256x256/apps/$ID.png" \
         "$ICONS/scalable/apps/$ID.svg" "$MIME/packages/$ID.xml"; do
  # -L as well: a broken symlink is not -e but still ours to remove.
  if [ -e "$f" ] || [ -L "$f" ]; then
    if [ "$DRY" = 1 ]; then echo "[dry-run] rm -f $f"; else rm -f "$f"; echo "removed $f"; fi
  fi
done

# Our desktop file in mimeapps.list. Values are ';'-separated lists ("a.desktop;b.desktop;"):
# only our entry is taken out, a line left empty goes, everything else stays as it was. A
# symlinked file (dotfile managers) is edited at its target, so the link stays.
clean_list() {
  local list="$1" target tmp
  target="$(readlink -f -- "$list")"
  tmp="$(mktemp "$(dirname "$target")/.mimeapps.XXXXXX")"
  awk -v id="$ID.desktop" '
    /^[^#[][^=]*=/ {
      eq = index($0, "="); key = substr($0, 1, eq - 1); value = substr($0, eq + 1)
      n = split(value, parts, ";"); kept = ""; hit = 0
      for (i = 1; i <= n; i++) {
        if (parts[i] == "") continue
        if (parts[i] == id) { hit = 1; continue }
        kept = kept parts[i] ";"
      }
      if (!hit) { print; next }
      if (kept == "") next
      if (substr(value, length(value)) != ";") kept = substr(kept, 1, length(kept) - 1)
      print key "=" kept; next
    }
    { print }' "$target" >"$tmp" || { rm -f "$tmp"; return 1; }
  chmod --reference="$target" "$tmp" 2>/dev/null || chmod 644 "$tmp"
  mv -f "$tmp" "$target"
}
seen=""
for list in "$CONFIG_HOME/mimeapps.list" "$HOME/.config/mimeapps.list" \
            "$APPS/mimeapps.list" "$HOME/.local/share/applications/mimeapps.list"; do
  case "$seen" in *"|$list|"*) continue ;; esac
  seen="$seen|$list|"
  [ -f "$list" ] || continue
  grep -q "[=;]$ID\.desktop\(;\|\$\)" "$list" || continue
  if [ "$DRY" = 1 ]; then echo "[dry-run] remove $ID.desktop from the lists in $list"
  else clean_list "$list"; echo "cleaned $list"; fi
done

if [ "$DRY" = 0 ]; then
  if command -v update-mime-database >/dev/null && [ -d "$MIME" ]; then update-mime-database "$MIME" || true; fi
  if command -v update-desktop-database >/dev/null && [ -d "$APPS" ]; then update-desktop-database "$APPS" || true; fi
  if command -v gtk-update-icon-cache >/dev/null && [ -d "$ICONS" ]; then gtk-update-icon-cache -q -t -f "$ICONS" || true; fi
  if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
  elif command -v kbuildsycoca5 >/dev/null; then kbuildsycoca5 --noincremental >/dev/null 2>&1 || true; fi
else
  echo "[dry-run] update-mime-database, update-desktop-database, gtk-update-icon-cache, kbuildsycoca6 (when available)"
fi
echo "done"
