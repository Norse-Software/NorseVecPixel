#!/usr/bin/env bash
# Builds the RELEASE AppImage inside a Podman container on Ubuntu 22.04 (glibc 2.35).
#
#   tools/podman/build-appimage.sh [options]
#
#   (default)     build the image if missing, build the AppImage into dist/NorseVecpixel-x86_64.AppImage,
#                 then check glibc compatibility. Nothing is copied elsewhere.
#   --deliver     afterwards run tools/deliver-appimage.sh ON THE HOST (versioned name in dist/ and,
#                 when NVP_RELEASES_DIR is set, also in that folder). Use it for real deliveries.
#   --no-cache    rebuild the image without podman's cache and empty the container target folder
#                 (the cargo registry is kept)
#   --shell       interactive shell in the build container
#   --check       only run the glibc/bundling check on the existing dist/NorseVecpixel-x86_64.AppImage
#   --dry-run     print the podman commands instead of running them
#   --check-needed=ELF  only check the DT_NEEDED libraries of one ELF file against the allowlist
#                 (used by tools/podman/test-podman-script.sh; the build runs it on every ELF)
#   -h, --help
#
# Environment: CARGO_BUILD_JOBS (default 6; leave some cores free for other work),
#   SOURCE_DATE_EPOCH (default: the time of the last commit; the program's build day),
#   NVP_CACHE (default ${XDG_CACHE_HOME:-$HOME/.cache}/norsevecpixel-podman, holds target/ and cargo/),
#   NVP_RELEASES_DIR (optional, used with --deliver: second folder for the versioned AppImage),
#   APPIMAGETOOL (host path of appimagetool; default tools/bin/appimagetool, else the main checkout's).
# The repository is mounted read-write at /src (only dist/ is written); the container never uses the
# repository's target/.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
image=norsevecpixel-build:ubuntu22.04
cache=${NVP_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/norsevecpixel-podman}
jobs=${CARGO_BUILD_JOBS:-6}
max_glibc=2.35
appimage=$root/dist/NorseVecpixel-x86_64.AppImage
deliver=0 nocache=0 shell=0 checkonly=0 dry=0 needed_only=""
for a in "$@"; do
    case $a in
        --deliver) deliver=1 ;;
        --no-cache) nocache=1 ;;
        --shell) shell=1 ;;
        --check) checkonly=1 ;;
        --dry-run) dry=1 ;;
        --check-needed=*) needed_only=${a#--check-needed=} ;;
        -h|--help) sed -n '2,24p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $a (see --help)" >&2; exit 2 ;;
    esac
done

run() { # prints in dry-run mode, executes otherwise
    if [ "$dry" = 1 ]; then printf 'DRY:'; printf ' %q' "$@"; printf '\n'; else "$@"; fi
}

tool=${APPIMAGETOOL:-}
if [ -z "$tool" ]; then
    # A linked checkout has no tools/bin of its own: also look in the main checkout.
    main=$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
    for c in "$root/tools/bin/appimagetool" ${main:+"${main%/.git}/tools/bin/appimagetool"}; do
        if [ -f "$c" ]; then tool=$c; break; fi
    done
fi

# AppStream check of the metainfo file in the extracted AppImage (offline). Only a WARNING: the
# check never fails the build, because pedantic findings are common and a missing tool is not a
# broken AppImage. Uses appstreamcli from the host if there is one, else the one in the image.
check_metainfo() {
    local sq=$1 mi out rc=0
    mi=$(find "$sq/usr/share/metainfo" -name '*.metainfo.xml' 2>/dev/null | head -1)
    if [ -z "$mi" ]; then echo "   WARNING: no metainfo file in the AppImage"; return 0; fi
    if command -v appstreamcli >/dev/null 2>&1; then
        out=$(appstreamcli validate --no-net "$mi" 2>&1) || rc=$?
    elif command -v podman >/dev/null 2>&1 && podman image exists "$image"; then
        out=$(podman run --rm -v "$(dirname "$mi"):/m:ro" "$image" appstreamcli validate --no-net "/m/$(basename "$mi")" 2>&1) || rc=$?
    else
        echo "   WARNING: appstreamcli not available, metainfo not validated"; return 0
    fi
    if [ "$rc" = 0 ]; then
        echo "   OK: appstreamcli validate --no-net passed"
    elif grep -qE '^(E|W):|error|warning' <<<"$out" && ! grep -qE '^E:|: error' <<<"$out"; then
        echo "   WARNING: appstreamcli reports only warnings or pedantic findings:"; sed 's/^/     /' <<<"$out"
    else
        echo "   WARNING: appstreamcli validation failed (not fatal):"; sed 's/^/     /' <<<"$out"
    fi
    return 0
}

# Shared libraries the program may load at start (DT_NEEDED). Everything else must be linked in or
# loaded on demand (Vulkan, Wayland, X11 are opened with dlopen): a new dynamic dependency would
# make the AppImage fail on systems that lack it. glibc's own parts and fontconfig are on every
# desktop system (README: requirements).
needed_allow="libc.so.6 libm.so.6 libgcc_s.so.1 libfontconfig.so.1 ld-linux-x86-64.so.2 libpthread.so.0 libdl.so.2 librt.so.1"
check_needed() {
    local f=$1 lib bad=""
    while IFS= read -r lib; do
        case " $needed_allow " in *" $lib "*) ;; *) bad="$bad $lib" ;; esac
    done < <(readelf -d "$f" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')
    if [ -n "$bad" ]; then
        echo "FAIL: ${f##*/} needs libraries outside the allowlist:$bad" >&2; return 1
    fi
    echo "   OK: ${f##*/} needs only allowlisted libraries"
}

if [ -n "$needed_only" ]; then check_needed "$needed_only"; exit $?; fi

# The extraction folder of check_glibc, removed however the script ends.
check_tmp=""
trap '[ -z "$check_tmp" ] || rm -rf "$check_tmp"' EXIT

check_glibc() {
    local f=$1
    [ -f "$f" ] || { echo "ERROR: $f does not exist" >&2; return 1; }
    local tmp rc=0
    tmp=$(mktemp -d); check_tmp=$tmp
    ( cd "$tmp" && "$f" --appimage-extract >/dev/null )
    local sq=$tmp/squashfs-root
    echo "== compatibility check of $f"
    local maxg="" maxx="" bin g x
    while IFS= read -r bin; do
        file -b "$bin" | grep -q '^ELF' || continue
        g=$(objdump -T "$bin" 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -1 || true)
        x=$(objdump -T "$bin" 2>/dev/null | grep -o 'GLIBCXX_[0-9.]*' | sed 's/GLIBCXX_//' | sort -V | tail -1 || true)
        if [ -n "$g" ]; then maxg=$(printf '%s\n%s\n' "$maxg" "$g" | sort -V | tail -1); fi
        if [ -n "$x" ]; then maxx=$(printf '%s\n%s\n' "$maxx" "$x" | sort -V | tail -1); fi
        echo "   ${bin#"$sq"/}: GLIBC ${g:--} GLIBCXX ${x:--}"
        check_needed "$bin" || rc=1
    done < <(find "$sq" -type f)
    echo "   highest GLIBC_${maxg:-none}  highest GLIBCXX_${maxx:-none}"
    if [ -n "$maxg" ] && [ "$(printf '%s\n%s\n' "$max_glibc" "$maxg" | sort -V | tail -1)" != "$max_glibc" ]; then
        echo "FAIL: needs GLIBC_$maxg, above GLIBC_$max_glibc" >&2; rc=1
    fi
    # GPU drivers, the Vulkan loader and windowing libraries must come from the host
    local bundled
    bundled=$(find "$sq" \( -name 'libvulkan*' -o -name '*_icd*.json' -o -name 'libGL.so*' -o -name 'libGLX*' -o -name 'libEGL*' \
        -o -name 'libwayland*' -o -name 'libX11*' -o -name 'libxcb*' -o -name 'libxkbcommon*' -o -name 'libdrm*' \) | head -20)
    if [ -n "$bundled" ]; then
        echo "FAIL: libraries that must stay on the host are bundled:" >&2; echo "$bundled" >&2; rc=1
    else
        echo "   OK: no Vulkan loader, GPU driver or windowing library bundled"
    fi
    check_metainfo "$sq"
    # no host paths in the program: neither the checkout nor the home folder of the builder
    local main=$sq/usr/bin/norsevecpixel needle
    for needle in "$root" "$HOME"; do
        [ ${#needle} -gt 1 ] || continue
        if strings -a "$main" | grep -qF -- "$needle"; then
            echo "FAIL: $needle found in the binary:" >&2; strings -a "$main" | grep -F -- "$needle" | head -5 >&2; rc=1
        else
            echo "   OK: $needle not in the binary"
        fi
    done
    rm -rf "$tmp"; check_tmp=""
    if [ $rc = 0 ]; then echo "== check passed"; fi
    return $rc
}

if [ "$checkonly" = 1 ]; then
    if [ "$dry" = 1 ]; then echo "DRY: check_glibc $appimage (objdump -T on every ELF, limit GLIBC_$max_glibc; readelf -d DT_NEEDED allowlist; check_metainfo: appstreamcli validate --no-net, warn only)"; exit 0; fi
    check_glibc "$appimage"; exit $?
fi

if [ "$dry" != 1 ]; then command -v podman >/dev/null || { echo "podman is not installed" >&2; exit 1; }; fi

build_image() {
    local args=(build -t "$image" -f "$root/tools/podman/Containerfile")
    if [ "$nocache" = 1 ]; then args+=(--no-cache); fi
    if [ "$nocache" = 1 ] || [ "$dry" = 1 ] || ! podman image exists "$image"; then
        echo "== building image $image"
        run podman "${args[@]}" "$root/tools/podman"
    fi
}
# The build day the program knows (update reminder, crates/nvp-update/build.rs) is the time of the
# commit, so the same commit builds the same file. SOURCE_DATE_EPOCH from the caller wins.
sde=${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct 2>/dev/null || true)}
common=(--rm --userns=keep-id -e HOME=/tmp -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target
    -e CARGO_BUILD_JOBS="$jobs" -e APPIMAGE_EXTRACT_AND_RUN=1 -e NVP_IN_CONTAINER=1
    -v "$root:/src" -v "$cache:/cache")
if [ -n "$tool" ]; then common+=(-v "$tool:/opt/appimagetool/appimagetool:ro" -e APPIMAGETOOL=/opt/appimagetool/appimagetool); fi
if [ -n "$sde" ]; then common+=(-e SOURCE_DATE_EPOCH="$sde"); fi

build_image
run mkdir -p "$cache/target" "$cache/cargo" "$root/dist"
if [ "$nocache" = 1 ]; then echo "== emptying $cache/target"; run find "$cache/target" -mindepth 1 -delete; fi

if [ "$shell" = 1 ]; then
    run podman run -it "${common[@]}" "$image" bash
    exit 0
fi
if [ -z "$tool" ] && [ "$dry" != 1 ]; then echo "appimagetool not found: set APPIMAGETOOL or put it in tools/bin/" >&2; exit 1; fi

echo "== building in the container ($jobs cargo jobs, cache $cache)"
start=$(date +%s)
run podman run "${common[@]}" "$image" bash -c \
    'rustc --version && ldd --version | head -1 && cargo xtask appimage --no-deliver'
echo "== build time: $(( $(date +%s) - start )) s"

if [ "$dry" = 1 ]; then echo "DRY: check_glibc $appimage (then check_metainfo: appstreamcli validate --no-net, warn only)"; else check_glibc "$appimage"; fi
if [ "$deliver" = 1 ]; then
    echo "== delivering on the host"
    run bash "$root/tools/deliver-appimage.sh" "$appimage" NorseVecpixel
else
    echo "== not delivered (use --deliver for the versioned copy; NVP_RELEASES_DIR adds a second folder)"
fi
