#!/usr/bin/env bash
# Prints how often each release file of a GitHub repository has been downloaded.
#
#   tools/release-stats.sh [--traffic] [OWNER/REPO]       default: Norse-Software/NorseVecPixel
#     --traffic   also print GitHub's clone and view counts for the last 14 days (needs `gh` logged in
#                 as someone with push access; GitHub keeps only 14 days, so run it now and then)
#
# The numbers are GitHub's own per-file `download_count`. They count every download of the file,
# including robots, mirrors and the program's own update downloads, so they are a rough measure of
# interest and NOT a count of people. The program itself never reports anything.
# Needs `curl` and `python3`; uses `gh` for a higher rate limit when it is installed and logged in.
set -euo pipefail
TRAFFIC=0
if [ "${1:-}" = "--traffic" ]; then TRAFFIC=1; shift; fi
REPO="${1:-Norse-Software/NorseVecPixel}"
case "$REPO" in
  */*) ;;
  *) echo "usage: release-stats.sh OWNER/REPO" >&2; exit 2 ;;
esac
case "$REPO" in *[!A-Za-z0-9._/-]*) echo "release-stats.sh: odd characters in the repository name" >&2; exit 2 ;; esac

fetch() {
  if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
    gh api --paginate "repos/$REPO/releases?per_page=100"
  else
    curl -fsSL -H 'Accept: application/vnd.github+json' "https://api.github.com/repos/$REPO/releases?per_page=100"
  fi
}

fetch | python3 -I -c '
import json, sys
text = sys.stdin.read()
# `gh --paginate` prints one JSON array per page; join them.
dec = json.JSONDecoder()
pos, releases = 0, []
while pos < len(text):
    while pos < len(text) and text[pos].isspace():
        pos += 1
    if pos >= len(text):
        break
    obj, pos = dec.raw_decode(text, pos)
    releases.extend(obj if isinstance(obj, list) else [obj])
total = 0
for r in releases:
    files = [(a["name"], a["download_count"]) for a in r.get("assets", [])]
    n = sum(c for _, c in files)
    total += n
    tag = r.get("tag_name", "?") + (" (pre-release)" if r.get("prerelease") else "")
    print(f"{tag}: {n} downloads")
    for name, c in sorted(files, key=lambda x: -x[1]):
        print(f"    {c:6d}  {name}")
print(f"Total: {total} downloads in {len(releases)} releases")
'

if [ "$TRAFFIC" = 1 ]; then
  if ! { command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; }; then
    echo "--traffic needs gh, logged in with push access to $REPO" >&2; exit 1
  fi
  for kind in clones views; do
    gh api "repos/$REPO/traffic/$kind" | python3 -I -c '
import json, sys
kind = sys.argv[1]
d = json.load(sys.stdin)
days = d.get(kind, [])
busy = [x for x in days if x["count"]]
print("Last 14 days, " + kind + ": " + str(d["count"]) + " total, " + str(d["uniques"]) + " unique (days with activity: " + str(len(busy)) + ")")
' "$kind"
  done
fi
