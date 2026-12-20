#!/usr/bin/env python3
"""Checks the interface messages (assets/lang/*.ftl) against each other and against the code.

  python3 tools/i18n/check.py            report problems; exit 1 on an error
  python3 tools/i18n/check.py --strict   untranslated messages are errors too
  python3 tools/i18n/check.py --list-missing nb   print the ids a language still lacks

Errors:
  * a message id used in the Rust code (tr!("id"), tr("id"), tr_attr("id", ..), or any string
    literal equal to a defined id) that en-US.ftl does not define;
  * an id in another language that en-US.ftl does not have;
  * a message whose variables ($name) differ from the English one;
  * a duplicate id inside one file.
Warnings (errors with --strict):
  * an English message that a language has not translated yet;
  * an English message that no Rust source mentions (unused).

A message that is built from a table of ids (a list of "menu-file", "menu-edit" ...) counts as
used as long as the id appears as a string literal anywhere in crates/*/src.
"""
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
LANG_DIR = os.path.join(ROOT, "assets", "lang")
SOURCE = "en-US"
PSEUDO = {"qps-plocm"}

ID_LINE = re.compile(r"^([A-Za-z][A-Za-z0-9_-]*)\s*=")
ATTR_LINE = re.compile(r"^\s+\.([A-Za-z][A-Za-z0-9_-]*)\s*=")
VAR = re.compile(r"\$([A-Za-z][A-Za-z0-9_-]*)")
# tr!("id", ..), tr("id"), tr_attr("id", "attr"), tr_args("id", ..), nvp_i18n::tr!( ... ).
CALL = re.compile(r'\btr(?:_attr|_args)?!?\(\s*"([A-Za-z][A-Za-z0-9_-]*)"')
LITERAL = re.compile(r'"([a-z][a-z0-9]*(?:-[a-z0-9]+)+)"')


def parse(path):
    """Returns ({id: set(variables)}, {id: set(attributes)}, [duplicate ids])."""
    msgs, attrs, dups = {}, {}, []
    current = None
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.startswith("#"):
                continue
            m = ID_LINE.match(line)
            if m:
                current = m.group(1)
                if current in msgs:
                    dups.append(current)
                msgs.setdefault(current, set())
                attrs.setdefault(current, set())
                msgs[current].update(VAR.findall(line.split("=", 1)[1]))
                continue
            if current is None:
                continue
            a = ATTR_LINE.match(line)
            if a:
                attrs[current].add(a.group(1))
            if line.strip():
                msgs[current].update(VAR.findall(line))
    return msgs, attrs, dups


def rust_sources():
    for base, dirs, files in os.walk(os.path.join(ROOT, "crates")):
        dirs[:] = [d for d in dirs if d not in ("target", "tests_data")]
        for name in files:
            if name.endswith(".rs"):
                yield os.path.join(base, name)


def main():
    strict = "--strict" in sys.argv
    errors, warnings = [], []
    langs = {}
    for name in sorted(os.listdir(LANG_DIR)):
        if name.endswith(".ftl"):
            langs[name[:-4]] = parse(os.path.join(LANG_DIR, name))
    if SOURCE not in langs:
        print(f"error: {SOURCE}.ftl is missing")
        return 1
    en, en_attrs, en_dups = langs[SOURCE]
    for d in en_dups:
        errors.append(f"{SOURCE}: duplicate id {d}")

    if "--list-missing" in sys.argv:
        code = sys.argv[sys.argv.index("--list-missing") + 1]
        for i in sorted(set(en) - set(langs.get(code, ({}, {}, []))[0])):
            print(i)
        return 0

    for code, (msgs, attrs, dups) in langs.items():
        if code == SOURCE:
            continue
        for d in dups:
            errors.append(f"{code}: duplicate id {d}")
        for i in sorted(set(msgs) - set(en)):
            errors.append(f"{code}: {i} is not a message of {SOURCE}")
        for i in sorted(set(en) - set(msgs)):
            warnings.append(f"{code}: {i} is not translated")
        for i in sorted(set(msgs) & set(en)):
            if msgs[i] != en[i]:
                errors.append(
                    f"{code}: {i} uses variables {sorted(msgs[i])}, English has {sorted(en[i])}"
                )
            if attrs[i] != en_attrs[i]:
                errors.append(
                    f"{code}: {i} has attributes {sorted(attrs[i])}, English has {sorted(en_attrs[i])}"
                )

    used_calls, used_literals = {}, set()
    for path in rust_sources():
        try:
            text = open(path, encoding="utf-8").read()
        except OSError:
            continue
        rel = os.path.relpath(path, ROOT)
        # The localisation crate's own docs and tests call made-up ids on purpose.
        for m in ([] if "nvp-i18n" in rel else CALL.finditer(text)):
            used_calls.setdefault(m.group(1), rel)
        used_literals.update(LITERAL.findall(text))
    for i, where in sorted(used_calls.items()):
        if i not in en:
            errors.append(f"{where}: uses {i}, which {SOURCE}.ftl does not define")
    for i in sorted(en):
        if i not in used_calls and i not in used_literals:
            warnings.append(f"{SOURCE}: {i} is not used by any source file")

    for w in warnings:
        print(("error: " if strict else "warning: ") + w)
    for e in errors:
        print("error: " + e)
    bad = bool(errors) or (strict and bool(warnings))
    total = len(en)
    for code, (msgs, _, _) in sorted(langs.items()):
        if code != SOURCE:
            have = len(set(msgs) & set(en))
            print(f"{code}: {have} of {total} messages translated")
    print("i18n check: " + ("FAILED" if bad else "ok"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
