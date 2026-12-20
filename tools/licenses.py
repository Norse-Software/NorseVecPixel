#!/usr/bin/env python3
"""Lists the licence of every crate the program is built from and checks that each one can be
used under a permissive licence. Writes docs/THIRD_PARTY_LICENSES.md; exits 1 on a problem.

    python3 tools/licenses.py          # write the files and check
    python3 tools/licenses.py --check  # check only (also that both generated files are current)

Also writes assets/THIRD_PARTY_NOTICES.txt: the licence texts of all third-party crates, the same
text only once, because their licences ask for the copyright notice to travel with the program.
The program embeds this file (Help > About > Licences).

It also checks the crates of the plugin SDK (sdk/Cargo.lock; not part of the program, listed in a
section of their own), and fails when a licence text of the GNU family (GPL, LGPL, AGPL) turns up
in a crate's licence files anywhere but in the one known, documented case (KNOWN_COPYLEFT).
"""
import hashlib, io, json, os, re, subprocess, sys

ALLOWED = {
    "MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause",
    "ISC", "Zlib", "Unicode-3.0", "Unlicense", "0BSD", "BSL-1.0", "CC0-1.0",
    "CDLA-Permissive-2.0", "OFL-1.1", "Ubuntu-font-1.0",
    # University of Illinois/NCSA (permissive, BSD-like): libfuzzer-sys, which rav1e (AVIF
    # export) lists only for fuzzing builds; it is never compiled into the program.
    "NCSA",
}

# Crates whose licence text of the GNU family is reproduced on purpose, with the reason. Anything
# else of that family is a problem: a dual-licensed crate is used under its permissive choice (see
# used_under) and the text of the licence not chosen is left out of the notices.
KNOWN_COPYLEFT = {
    "wayland-protocols-plasma": (
        "the crate's own code is MIT, but winit compiles Rust bindings generated from KDE's blur.xml "
        "protocol description (LGPL-2.1-or-later) into the program; see docs/THIRD_PARTY_LICENSES.md"),
}
COPYLEFT_TEXT = re.compile(r"GNU (?:LESSER |LIBRARY |AFFERO )?GENERAL PUBLIC LICENSE", re.I)


def alternatives(expr):
    """The ways an SPDX expression can be satisfied, each a set of licences that must all apply."""
    expr = expr.replace("/", " OR ")
    tokens = re.findall(r"\(|\)|[^\s()]+(?: WITH [^\s()]+)?", expr)
    pos = 0

    def parse_or():
        nonlocal pos
        alts = parse_and()
        while pos < len(tokens) and tokens[pos] == "OR":
            pos += 1
            alts = alts + parse_and()
        return alts

    def parse_and():
        nonlocal pos
        alts = parse_atom()
        while pos < len(tokens) and tokens[pos] == "AND":
            pos += 1
            more = parse_atom()
            alts = [a | b for a in alts for b in more]
        return alts

    def parse_atom():
        nonlocal pos
        t = tokens[pos]
        pos += 1
        if t == "(":
            alts = parse_or()
            pos += 1
            return alts
        return [frozenset([t])]

    return parse_or()


def used_under(lic):
    """For an expression with a non-permissive alternative: the permissive choice that is used
    ("Apache-2.0 OR GPL-2.0-only" -> "Apache-2.0"), else None."""
    alts = alternatives(lic)
    if all(all(l in ALLOWED for l in alt) for alt in alts):
        return None
    for alt in alts:
        if all(l in ALLOWED for l in alt):
            return " AND ".join(sorted(alt))
    return None


def shown_licence(lic):
    choice = used_under(lic)
    return f"{lic} (used under {choice})" if choice else lic


NOTICE_FILES = re.compile(r"^(LICEN[CS]E|COPYING|UNLICENSE|NOTICE|COPYRIGHT)([-_.].*)?$", re.I)


def notice_texts(pkg):
    """The licence files of a crate (also in its fonts/ and licenses/ folders), as (name, text)."""
    root = os.path.dirname(pkg["manifest_path"])
    found = []
    for dirpath, dirs, files in os.walk(root):
        depth = os.path.relpath(dirpath, root).count(os.sep) + (0 if dirpath == root else 1)
        if depth > 2:
            dirs[:] = []
            continue
        folder = os.path.basename(dirpath).lower()
        for name in sorted(files):
            plain = dirpath == root and NOTICE_FILES.match(name)
            nested = folder in ("fonts", "licenses", "license", "licences") and name.lower().endswith(".txt")
            if plain or nested:
                with open(os.path.join(dirpath, name), encoding="utf-8", errors="replace") as f:
                    found.append((name, f.read().strip()))
    return found


def build_notices(packages, problems):
    """The notices file: one section per distinct text, listing the crates that carry it."""
    groups = {}
    missing = []
    missing_pkgs = []
    for p in packages:
        files = notice_texts(p)
        if used_under(p.get("license") or ""):
            # Used under its permissive choice: the text of the copyleft licence is left out.
            files = [(n, t) for n, t in files if not COPYLEFT_TEXT.search(t)]
        if not files:
            missing.append(f'{p["name"]} {p["version"]} ({p.get("license")})')
            missing_pkgs.append(p)
            continue
        for _, text in files:
            if COPYLEFT_TEXT.search(text) and p["name"] not in KNOWN_COPYLEFT:
                problems.append((p["name"], p["version"], "unexpected GPL/LGPL/AGPL licence text in its licence files"))
            key = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
            groups.setdefault(key, [text, []])[1].append(f'{p["name"]} {p["version"]}')
    out = []
    for text, crates in sorted(groups.values(), key=lambda g: (-len(g[1]), g[1][0])):
        out.append("==== " + ", ".join(sorted(set(crates))) + "\n" + text + "\n")
    # Crates that ship no licence file (it lives at the root of their repository): say what they
    # are licensed under and who holds the copyright; the standard texts are above.
    if missing_pkgs:
        lines = []
        for p in sorted(missing_pkgs, key=lambda p: (p["name"], p["version"])):
            who = ", ".join(p.get("authors") or []) or "the authors of the crate"
            lines.append(f'{p["name"]} {p["version"]}: {shown_licence(p.get("license") or "")}; copyright {who}; {p.get("repository") or ""}')
        out.append("==== Crates whose source carries no licence file\n"
                   "These crates are licensed under the licence named after each one (the standard "
                   "texts of MIT, Apache-2.0, BSD, Zlib and the others are given in the sections "
                   "above); the copyright is held by the authors named.\n\n" + "\n".join(lines) + "\n")
    # Data files that ship inside the program (not crates): their own notices, kept verbatim.
    for path, title in DATA_NOTICES:
        try:
            out.append("==== " + title + "\n" + open(path, encoding="utf8").read() + "\n")
        except OSError as e:
            problems.append((path, "", f"cannot be read ({e.strerror})"))
    return "\n".join(out), missing


# (file, heading) of data embedded in the program whose licence must be reproduced.
DATA_NOTICES = [
    ("crates/nvp-text/data/hyph/LICENSES.txt", "Hyphenation patterns (hyph-utf8, crates/nvp-text/data/hyph)"),
    ("assets/fonts/OFL.txt", "Noto Sans, the interface font (assets/fonts, SIL Open Font License 1.1)"),
    ("assets/fonts/OFL-Anton.txt", "Anton, a display font for captions (assets/fonts/Anton-Regular.ttf, unmodified; Copyright 2020 The Anton Project Authors; SIL Open Font License 1.1)"),
    ("assets/fonts/OFL-Oswald.txt", "Oswald, a display font for captions (assets/fonts/Oswald-Variable.ttf, unmodified; Copyright 2016 The Oswald Project Authors; SIL Open Font License 1.1)"),
    ("assets/fonts/OFL-BebasNeue.txt", "Bebas Neue, a display font for captions (assets/fonts/BebasNeue-Regular.ttf, unmodified; the font file says Copyright 2019 The Bebas Neue Project Authors, the licence file says Copyright 2010 Dharma Type; SIL Open Font License 1.1)"),
    ("assets/fonts/OFL-ComicNeue.txt", "Comic Neue, a font for comic captions (assets/fonts/ComicNeue-Regular.ttf and ComicNeue-Bold.ttf, unmodified; Copyright 2014 The Comic Neue Project Authors; SIL Open Font License 1.1)"),
    ("crates/nvp-guard/LICENSE-MIT", "Norse RustGuard (trimmed copy as crates/nvp-guard; MIT OR Apache-2.0, used under MIT)"),
    ("crates/norse-textrender/LICENSE-MIT", "Norse TextRender (crates/norse-textrender; MIT OR Apache-2.0, used under MIT)"),
    ("crates/nvp-io/data/STANDARD_PDF_FONTS_LICENSE.txt", "Substitute outlines of the standard PDF fonts (hayro-font assets; BSD-3-Clause)"),
    ("crates/norse-textrender/NOTICE", "Norse TextRender: where its code and data come from (crates/norse-textrender/NOTICE)"),
]


def third_party(manifest=None):
    """(rows, problems, packages) of the third-party crates of a workspace's Cargo.lock."""
    cmd = ["cargo", "metadata", "--format-version", "1", "--locked"]
    if manifest:
        cmd += ["--offline", "--manifest-path", manifest]
    meta = json.loads(subprocess.check_output(cmd, text=True))

    # Path crates under third_party/ are vendored, modified copies of other people's crates: they
    # count as third-party (listed, licence texts reproduced); only our own crates are skipped.
    def vendored(p):
        return "/third_party/" in p["manifest_path"].replace(os.sep, "/")

    ours = {p["id"] for p in meta["packages"] if p["source"] is None and not vendored(p)}
    rows, bad = [], []
    for p in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
        if p["id"] in ours:
            continue
        lic = p.get("license") or ""
        if not lic:
            bad.append((p["name"], p["version"], "no licence given"))
            continue
        ok = any(all(l in ALLOWED for l in alt) for alt in alternatives(lic))
        rows.append((p["name"], p["version"], shown_licence(lic)))
        if not ok:
            bad.append((p["name"], p["version"], lic))
    return rows, bad, [p for p in meta["packages"] if p["id"] not in ours]


HEADER = """# Third-party licences

Generated by `tools/licenses.py` from `Cargo.lock`. Every crate is offered under a permissive licence
(MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, ...); where a crate offers a choice, the permissive one is
used and named ("used under ..."). The full licence texts are in each crate's source and in
`assets/THIRD_PARTY_NOTICES.txt` (Help > About > Licences). One exception follows.

## Exception: LGPL-2.1 protocol bindings through winit

`winit` (window handling) depends on `wayland-protocols-plasma`, whose own code is MIT. That crate
generates Rust bindings at build time from KDE's Wayland protocol descriptions, most of which are
licensed LGPL-2.1-or-later. `winit` uses one of them, `org_kde_kwin_blur` from `blur.xml`
(LGPL-2.1-or-later), and the generated interface tables for it are compiled into the program (the
interface names are present in a release binary; those of the other KDE protocols are not, because
nothing uses them). So the program is not built from permissively licensed material only: it
contains bindings generated from an LGPL-2.1-or-later protocol description. The LGPL-2.1 text is
reproduced in `assets/THIRD_PARTY_NOTICES.txt` (the `wayland-protocols-plasma` section), and the
protocol file is public in the `wayland-protocols-plasma` crate and at
https://invent.kde.org/libraries/plasma-wayland-protocols. Whether generated interface tables of
this kind carry the LGPL's terms has not been settled for this project.

"""


def write_rows(f, rows):
    f.write("| Crate | Version | Licence |\n|---|---|---|\n")
    for n, v, l in rows:
        if n in KNOWN_COPYLEFT:
            l += " (generated bindings: LGPL-2.1-or-later, see above)"
        f.write(f"| {n} | {v} | {l} |\n")


def main():
    rows, bad, third = third_party()
    sdk_rows, sdk_bad, _ = third_party("sdk/Cargo.toml")
    bad += [(n, v, l + " (plugin SDK)") for n, v, l in sdk_bad]
    notices, missing = build_notices(third, bad)
    if missing:
        print(f"NOTE: {len(missing)} crates carry no licence file; they are listed by name and licence")
    md = io.StringIO()
    md.write(HEADER + "## The program\n\n")
    write_rows(md, rows)
    md.write("\n## The plugin SDK (`sdk/`, not part of the program)\n\n"
             "Crates that a plugin built with the SDK is compiled with (`sdk/Cargo.lock`).\n\n")
    write_rows(md, sdk_rows)
    outputs = [("assets/THIRD_PARTY_NOTICES.txt", notices), ("docs/THIRD_PARTY_LICENSES.md", md.getvalue())]
    if "--check" in sys.argv:
        for path, want in outputs:
            try:
                current = open(path, encoding="utf8").read()
            except OSError:
                current = None
            if current != want:
                bad.append((path, "", "is out of date: run tools/licenses.py"))
    else:
        for path, want in outputs:
            with open(path, "w", encoding="utf8") as f:
                f.write(want)
    for n, v, l in bad:
        print(f"PROBLEM: {n} {v}: {l}")
    print(f"{len(rows)} third-party crates, {len(sdk_rows)} SDK crates, {len(bad)} problems")
    sys.exit(1 if bad else 0)


main()
