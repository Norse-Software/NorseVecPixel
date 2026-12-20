#!/usr/bin/env python3
"""Fails when the package recipes, the install list and the desktop/metainfo/mime files diverge.

packaging/files.txt is the one install list. Every recipe (Flatpak, RPM spec, PKGBUILD, Nix flake, deb script)
must install every entry, the desktop file, metainfo and mime file must agree on the application id and
media types, and the AppImage builder (xtask) must ship the same data files.

    python3 tools/packaging/check_lists.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
APP_ID = "no.norsesoftware.norsevecpixel"
errors = []
HOME_DIR = "/ho" + "me/"


def err(msg):
    errors.append(msg)


def read(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


def entries():
    out = []
    for line in read("packaging/files.txt").splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            src, dst = line.split()
            out.append((src, dst))
    return out


def main():
    items = entries()
    for src, dst in items:
        if not (ROOT / src).is_file():
            err(f"files.txt: source missing: {src}")
        if HOME_DIR in src or HOME_DIR in dst:
            err(f"files.txt: absolute path: {src} {dst}")
    # Recipes: each must mention the source path and the destination file name of every entry.
    recipes = {
        "flatpak": "packaging/flatpak/%s.yml" % APP_ID,
        "rpm": "packaging/rpm/norsevecpixel.spec",
        "arch": "packaging/arch/PKGBUILD",
        "nix": "packaging/nix/flake.nix",
    }
    for name, rel in recipes.items():
        text = read(rel)
        for src, dst in items:
            base = dst.rsplit("/", 1)[1]
            if src not in text:
                err(f"{name}: does not install {src}")
            if base not in text:
                err(f"{name}: wrong or missing destination {base} for {src}")
        if name != "nix" and "target/release/norsevecpixel" not in text:
            err(f"{name}: does not install the binary")
    deb = read("packaging/deb/build-deb.sh")
    if "files.txt" not in deb:
        err("deb: build script does not read packaging/files.txt")
    if "libvulkan1" not in deb or "libfontconfig1" not in deb:
        err("deb: Vulkan loader / fontconfig dependency missing")
    for name in ("rpm", "arch"):
        text = read(recipes[name])
        if "ulkan" not in text or "ontconfig" not in text:
            err(f"{name}: Vulkan loader / fontconfig dependency missing")
    # Application id everywhere.
    desktop = read("assets/%s.desktop" % APP_ID)
    meta = read("assets/%s.metainfo.xml" % APP_ID)
    mime = read("assets/%s.mime.xml" % APP_ID)
    if f"Icon={APP_ID}" not in desktop:
        err("desktop: Icon is not the application id")
    if f"<id>{APP_ID}</id>" not in meta:
        err("metainfo: id differs")
    if f"{APP_ID}.desktop" not in meta:
        err("metainfo: launchable differs")
    # Media types: desktop MimeType = metainfo <mediatype> (plus nothing missing in either).
    d_types = set(re.search(r"^MimeType=(.*)$", desktop, re.M).group(1).strip(";").split(";"))
    m_types = set(re.findall(r"<mediatype>([^<]+)</mediatype>", meta))
    for t in sorted(d_types - m_types):
        err(f"media type only in the desktop file: {t}")
    for t in sorted(m_types - d_types):
        err(f"media type only in the metainfo: {t}")
    if "application/x-norsevecpixel-document" not in mime:
        err("mime xml lost the document type")
    # The AppImage builder ships the same data files.
    xt = read("xtask/src/main.rs")
    for needle in ("{APP_ID}.desktop", "{APP_ID}.metainfo.xml", "{APP_ID}.xml", "{APP_ID}.png", "{APP_ID}.svg"):
        if needle not in xt:
            err(f"xtask AppImage list no longer mentions {needle}")
    # Man page and README exist, no personal data.
    for rel in ("packaging/README.md", "packaging/man/norsevecpixel.1"):
        if not (ROOT / rel).is_file():
            err(f"missing {rel}")
    for p in (ROOT / "packaging").rglob("*"):
        if p.is_file():
            t = p.read_text(encoding="utf-8", errors="replace")
            if HOME_DIR in t:
                err(f"{p.relative_to(ROOT)}: contains an absolute home path")
    if errors:
        print("packaging check failed:")
        for e in errors:
            print("  -", e)
        return 1
    print(f"packaging lists agree ({len(items)} install entries, {len(d_types)} media types)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
