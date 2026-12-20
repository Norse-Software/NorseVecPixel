#!/usr/bin/env bash
# Regenerates the README pictures (docs/media/*.png), the GIFs
# (docs/media/hero-*.gif) and the example documents (examples/*.nvp). Every shot is
# of the floating layout, in the Rose and Navy colour looks (dark and light).
#
# Usage: tools/readme-media.sh [--only hero,effects,zoom,layout,mask,warp,hdr,arrange,motion,meme,
#                                      effects3d,library,templates,memewin]
#                              [--binary PATH] [--no-build] [--work DIR]
#
# How it works: every shot starts its own copy of the program inside a nested
# compositor that has no screen (gamescope --backend headless, 2400 x 1500
# pixels, interface scale 1.5), with private XDG folders in a temporary
# directory, so no personal settings, recent files or desktop ever show up.
# The agent API is switched on in that private configuration, and
# tools/media/make.py drives the program through `norsevecpixel --mcp-stdio`:
# the scenes are built from shapes, fills, filters and text in the bundled
# Noto Sans (tools/media/scenes.py), the pictures are `render_screenshot`
# answers (the program's own window pixels), and the GIFs are frames of the
# same assembled with ffmpeg (palettegen + paletteuse).
#
# Needs: a Vulkan GPU, gamescope, ffmpeg, Python 3 with Pillow and python-xlib
# (the File > Export window and the Histogram panel have no agent command, so they
# are opened with clicks sent by XTEST to gamescope's own nested X server only). Takes a few
# minutes. The pictures differ slightly between machines (fonts installed on
# the system are listed in the program, GPU name in the status bar).
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
binary=""
build=1
args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary=${2:?--binary needs a path}; shift 2 ;;
    --no-build) build=0; shift ;;
    --only|--work) args+=("$1" "${2:?$1 needs a value}"); shift 2 ;;
    -h|--help) sed -n '2,23p' "$0"; exit 0 ;;
    *) echo "readme-media: unknown argument $1" >&2; exit 2 ;;
  esac
done

for tool in gamescope ffmpeg python3; do
  command -v "$tool" >/dev/null || { echo "readme-media: $tool is needed" >&2; exit 1; }
done
python3 -c 'import PIL' 2>/dev/null || { echo "readme-media: Python Pillow is needed" >&2; exit 1; }
python3 -c 'import Xlib.ext.xtest' 2>/dev/null || { echo "readme-media: python-xlib is needed" >&2; exit 1; }

if [ -z "$binary" ]; then
  target=${CARGO_TARGET_DIR:-$repo/target}
  binary="$target/release/norsevecpixel"
  if [ "$build" = 1 ]; then
    (cd "$repo" && cargo build --release -p nvp-app)
  fi
fi
[ -x "$binary" ] || { echo "readme-media: no program at $binary" >&2; exit 1; }

cd "$repo/tools/media"
exec python3 make.py --binary "$binary" "${args[@]}"
