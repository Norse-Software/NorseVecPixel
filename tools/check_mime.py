#!/usr/bin/env python3
"""Fails when a file extension the program opens has no MIME type in the desktop file.

Reads the lists from the source (OPENABLE in crates/nvp-ui/src/app.rs, RAW_EXTENSIONS in
crates/nvp-raw/src/lib.rs), maps each extension to its MIME type with the table below and checks
assets/no.norsesoftware.norsevecpixel.desktop (MimeType=), the metainfo <mediatype> entries and
the .nvp glob of the shared-mime-info file. A new openable extension needs a line in EXT_MIME.

    python3 tools/check_mime.py
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP_ID = "no.norsesoftware.norsevecpixel"

EXT_MIME = {
    "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg", "webp": "image/webp",
    "tif": "image/tiff", "tiff": "image/tiff", "svg": "image/svg+xml",
    "svgz": "image/svg+xml-compressed",
    "psd": "image/vnd.adobe.photoshop", "exr": "image/x-exr", "hdr": "image/vnd.radiance",
    "ora": "image/openraster", "kra": "application/x-krita", "xcf": "image/x-xcf",
    "nvp": "application/x-norsevecpixel-document",
    "gif": "image/gif", "jxl": "image/jxl",
    "pdf": "application/pdf", "ai": "application/illustrator",
    "eps": "image/x-eps", "epsf": "image/x-eps", "ps": "application/postscript",
    "dxf": "image/vnd.dxf",
    # Camera RAW (names as in shared-mime-info; rwl and raw share Panasonic types there).
    "dng": "image/x-adobe-dng", "cr2": "image/x-canon-cr2", "nef": "image/x-nikon-nef",
    "nrw": "image/x-nikon-nrw", "arw": "image/x-sony-arw", "srf": "image/x-sony-srf",
    "sr2": "image/x-sony-sr2", "orf": "image/x-olympus-orf", "rw2": "image/x-panasonic-rw2",
    "rwl": "image/x-panasonic-rw2", "raw": "image/x-panasonic-rw", "pef": "image/x-pentax-pef",
    "3fr": "image/x-hasselblad-3fr", "iiq": "image/x-phaseone-iiq", "erf": "image/x-epson-erf",
    "mef": "image/x-mamiya-mef", "mos": "image/x-leaf-mos", "kdc": "image/x-kodak-kdc",
    "dcr": "image/x-kodak-dcr", "srw": "image/x-samsung-srw",
}


def string_list(text, anchor):
    start = text.index(anchor)
    end = text.index(";", start)
    return re.findall(r'"([a-z0-9]+)"', text[start:end])


def main():
    app = (ROOT / "crates/nvp-ui/src/app.rs").read_text()
    raw = (ROOT / "crates/nvp-raw/src/lib.rs").read_text()
    exts = set(string_list(app, "const OPENABLE")) | set(string_list(raw, "pub const RAW_EXTENSIONS"))
    desktop = (ROOT / f"assets/{APP_ID}.desktop").read_text()
    declared = set(re.search(r"^MimeType=(.*)$", desktop, re.M).group(1).strip(";").split(";"))
    meta = (ROOT / f"assets/{APP_ID}.metainfo.xml").read_text()
    provided = set(re.findall(r"<mediatype>([^<]+)</mediatype>", meta))
    problems = []
    for ext in sorted(exts):
        mime = EXT_MIME.get(ext)
        if mime is None:
            problems.append(f"extension .{ext} is opened by the program but has no entry in EXT_MIME")
        elif mime not in declared:
            problems.append(f".{ext}: {mime} is missing from MimeType= in the desktop file")
        elif mime not in provided:
            problems.append(f".{ext}: {mime} is missing from <provides><mediatype> in the metainfo")
    stale = declared - {EXT_MIME[e] for e in exts if e in EXT_MIME}
    for mime in sorted(stale):
        problems.append(f"{mime} is listed in the desktop file but no opened extension maps to it")
    if declared != provided:
        problems.append("desktop MimeType= and metainfo mediatypes differ: " + ", ".join(sorted(declared ^ provided)))
    mime_xml = (ROOT / f"assets/{APP_ID}.mime.xml").read_text()
    if 'type="application/x-norsevecpixel-document"' not in mime_xml or 'pattern="*.nvp"' not in mime_xml:
        problems.append("the mime XML does not define application/x-norsevecpixel-document for *.nvp")
    if problems:
        print("\n".join(problems))
        return 1
    print(f"ok: {len(exts)} extensions, {len(declared)} MIME types")
    return 0


sys.exit(main())
