#!/usr/bin/env bash
# Builds the headless container image of Norse Vecpixel (MCP server / CLI without a window).
#
#   tools/podman/build-headless.sh [options]
#
#   (default)     build the build image if missing, build the release binary inside it (Ubuntu
#                 22.04, glibc 2.35; cache outside the repository), stage it with
#                 Containerfile.headless and build norsevecpixel-headless:latest, then run
#                 `--help` and a small `--run` script (read-only root, `--tmpfs /tmp`) in the new
#                 image with no network as smoke tests.
#   --no-build    skip the cargo build and use the binary already in the cache
#   --tag NAME    image name (default norsevecpixel-headless:latest)
#   --dry-run     print the podman commands instead of running them
#   -h, --help
#
# Environment: CARGO_BUILD_JOBS (default 6), NVP_CACHE (default
#   ${XDG_CACHE_HOME:-$HOME/.cache}/norsevecpixel-podman; holds target/, cargo/ and headless-stage/).
# A release build needs several GB of memory: check `free -g` first on a shared machine.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
build_image=norsevecpixel-build:ubuntu22.04
tag=norsevecpixel-headless:latest
cache=${NVP_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/norsevecpixel-podman}
jobs=${CARGO_BUILD_JOBS:-6}
dry=0 nobuild=0
while [ $# -gt 0 ]; do
    case $1 in
        --dry-run) dry=1 ;;
        --no-build) nobuild=1 ;;
        --tag) shift; tag=${1:?--tag needs a name} ;;
        -h|--help) sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done

run() { # prints in dry-run mode, executes otherwise
    if [ "$dry" = 1 ]; then printf 'DRY:'; printf ' %q' "$@"; printf '\n'; else "$@"; fi
}

if [ "$dry" != 1 ]; then command -v podman >/dev/null || { echo "podman is not installed" >&2; exit 1; }; fi

stage=$cache/headless-stage
binary=$cache/target/release/norsevecpixel

if [ "$nobuild" != 1 ]; then
    if [ "$dry" = 1 ] || ! podman image exists "$build_image"; then
        echo "== building image $build_image"
        run podman build -t "$build_image" -f "$root/tools/podman/Containerfile" "$root/tools/podman"
    fi
    run mkdir -p "$cache/target" "$cache/cargo"
    echo "== building the release binary in the container ($jobs cargo jobs, cache $cache)"
    run podman run --rm --userns=keep-id -e HOME=/tmp -e CARGO_HOME=/cache/cargo \
        -e CARGO_TARGET_DIR=/cache/target -e CARGO_BUILD_JOBS="$jobs" -e NVP_IN_CONTAINER=1 \
        -v "$root:/src" -v "$cache:/cache" "$build_image" \
        bash -c 'rustc --version && cargo build --release --locked -p nvp-app'
fi

if [ "$dry" != 1 ] && [ ! -x "$binary" ]; then
    echo "ERROR: $binary does not exist (run without --no-build)" >&2; exit 1
fi
echo "== staging $stage"
run rm -rf "$stage"
run mkdir -p "$stage"
run cp "$binary" "$stage/norsevecpixel"
run cp "$root/tools/podman/Containerfile.headless" "$stage/Containerfile.headless"
# The licence of the program and the notices of everything it is built from travel with it.
run cp "$root/LICENSE" "$stage/LICENSE"
run cp "$root/assets/THIRD_PARTY_NOTICES.txt" "$stage/THIRD_PARTY_NOTICES.txt"
echo "== building image $tag"
run podman build -t "$tag" -f "$stage/Containerfile.headless" "$stage"
echo "== smoke test: --help in the image, no network, read-only"
run podman run --rm --network none --read-only "$tag" --help
# The run docs/HEADLESS.md recommends: read-only root with a small /tmp. A picture is written and
# opened again, so the isolated reader (scratch folder in /tmp) and the private settings folder
# are really used; /work is a tmpfs here, nothing reaches the host.
echo "== smoke test: --run with --read-only --tmpfs /tmp (export and reopen a picture)"
smoke='[{"name":"doc_new","args":{"width":64,"height":48}},{"name":"file_export","args":{"path":"/work/smoke.png","overwrite":true}},{"name":"file_open","args":{"path":"/work/smoke.png"}}]'
if [ "$dry" = 1 ]; then echo "DRY: (stdin) $smoke"; fi
printf '%s\n' "$smoke" | run podman run --rm -i --network none --read-only \
    --tmpfs /tmp:rw,noexec,nosuid,size=512m --tmpfs /work:rw,size=64m,mode=1777 \
    "$tag" --run /dev/stdin --allow-dir /work
echo "== done: podman run --rm -i -v \"\$PWD/out:/work:Z\" $tag"
