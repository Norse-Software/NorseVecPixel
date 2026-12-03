#!/usr/bin/env bash
# Tests tools/podman/build-headless.sh without a build: uses --dry-run and checks the commands.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
s=$here/build-headless.sh
fail=0
ok() { echo "ok:   $1"; }
bad() { echo "FAIL: $1" >&2; fail=1; }
export NVP_CACHE=/tmp/nvp-dry-cache
out=$(CARGO_BUILD_JOBS=3 bash "$s" --dry-run 2>&1)
has() { if grep -q -e "$1" <<<"$out"; then ok "$2"; else bad "$2"; fi; }
has 'podman build -t norsevecpixel-build:ubuntu22.04' "builds the build image"
has 'userns=keep-id' "keeps file ownership"
has 'CARGO_BUILD_JOBS=3' "passes the job count"
has 'CARGO_TARGET_DIR=/cache/target' "target dir in the cache"
has 'cargo.*build.*--release.*--locked.*nvp-app' "builds the release binary"
has 'Containerfile.headless' "uses the headless Containerfile"
has 'podman build -t norsevecpixel-headless:latest' "builds the runtime image"
has 'network none --read-only norsevecpixel-headless:latest --help' "smoke test without network"
has 'cp .*/LICENSE .*/headless-stage/LICENSE' "stages the licence"
has 'cp .*/assets/THIRD_PARTY_NOTICES.txt .*/headless-stage/THIRD_PARTY_NOTICES.txt' "stages the notices"
has 'read-only --tmpfs /tmp:rw\\,noexec\\,nosuid\\,size=512m' "read-only smoke test gives /tmp as tmpfs"
has 'norsevecpixel-headless:latest --run /dev/stdin --allow-dir /work' "read-only smoke test runs a script"
has '"file_open"' "the smoke script reopens a file (isolated reader in /tmp)"
if grep -q -e '--tmpfs /tmp:rw,noexec,nosuid,size=512m' "$here/../../docs/HEADLESS.md"; then ok "HEADLESS.md shows --read-only with --tmpfs /tmp"; else bad "HEADLESS.md shows --read-only with --tmpfs /tmp"; fi
if grep -q ':/src/target' <<<"$out"; then bad "repo target/ not mounted"; else ok "repo target/ not used"; fi
out=$(bash "$s" --dry-run --no-build --tag test/headless:1 2>&1)
if grep -q 'cargo.*build.*--release' <<<"$out"; then bad "--no-build skips cargo"; else ok "--no-build skips cargo"; fi
has 'podman build -t test/headless:1' "--tag names the image"
if bash "$s" --bogus >/dev/null 2>&1; then bad "unknown option refused"; else ok "unknown option refused"; fi
if bash "$s" --help | grep -q -e '--no-build'; then ok "help text"; else bad "help text"; fi
# The runtime image installs nothing graphical.
if grep -qiE 'libwayland|libx11|libvulkan|libxkb' "$here/Containerfile.headless"; then
    bad "no graphical libraries in the runtime image"
else
    ok "no graphical libraries in the runtime image"
fi
if grep -q 'COPY LICENSE THIRD_PARTY_NOTICES.txt /usr/share/doc/norsevecpixel/' "$here/Containerfile.headless"; then
    ok "licence and notices in /usr/share/doc/norsevecpixel"
else
    bad "licence and notices in /usr/share/doc/norsevecpixel"
fi
if [ $fail = 0 ]; then echo "all passed"; fi
exit $fail
