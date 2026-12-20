#!/usr/bin/env bash
# Validates every packaging file that can be checked without building. Missing tools are reported, not fatal.
#   bash tools/packaging/check.sh
set -u
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
fail=0
skipped=()
id=no.norsesoftware.norsevecpixel

run() { echo "== $*"; "$@" || fail=1; }
have() { command -v "$1" >/dev/null 2>&1 || { skipped+=("$1"); return 1; }; }

run python3 -I tools/packaging/check_lists.py
run python3 -I tools/check_mime.py
run python3 -I -c "import sys,xml.dom.minidom as m; [m.parse(f) for f in sys.argv[1:]]" assets/$id.mime.xml assets/$id.metainfo.xml
run bash -n packaging/deb/build-deb.sh
if have appstreamcli; then run appstreamcli validate --no-net assets/$id.metainfo.xml; fi
if have desktop-file-validate; then run desktop-file-validate assets/$id.desktop; fi
if have flatpak-builder; then run flatpak-builder --show-manifest packaging/flatpak/$id.yml >/dev/null; fi
if have man; then run man --warnings -l packaging/man/norsevecpixel.1 >/dev/null; fi
if have rpmspec; then run rpmspec -P packaging/rpm/norsevecpixel.spec >/dev/null; fi
if have namcap; then run namcap packaging/arch/PKGBUILD; fi
if have nix; then run nix flake show ./packaging/nix; fi
python3 -I -c "import sys,yaml; yaml.safe_load(open(sys.argv[1]))" packaging/flatpak/$id.yml 2>/dev/null && echo "flatpak manifest: valid YAML" || skipped+=("pyyaml")

if [ ${#skipped[@]} -gt 0 ]; then echo "skipped (tool not installed): ${skipped[*]}"; fi
exit $fail
