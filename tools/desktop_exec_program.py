#!/usr/bin/env python3
"""Prints the program path of the Exec= line of a desktop entry, unquoted by the rules of the
XDG Desktop Entry Specification (string escapes first, then the quoting of the Exec key).

    python3 -I tools/desktop_exec_program.py <file.desktop>

Used by tools/integration/test-install.sh to check that a quoted Exec= really names the starter.
"""
import sys


def unescape_string(value: str) -> str:
    out, i = [], 0
    table = {"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}
    while i < len(value):
        c = value[i]
        if c == "\\" and i + 1 < len(value) and value[i + 1] in table:
            out.append(table[value[i + 1]])
            i += 2
        else:
            out.append(c)
            i += 1
    return "".join(out)


def first_argument(exec_value: str) -> str:
    s = unescape_string(exec_value)
    if not s.startswith('"'):
        return s.split(" ", 1)[0]
    out, i = [], 1
    while i < len(s):
        c = s[i]
        if c == '"':
            return "".join(out)
        if c == "\\" and i + 1 < len(s) and s[i + 1] in '"`$\\':
            i += 1
            c = s[i]
        elif c in '`$':
            raise SystemExit(f"unescaped {c!r} inside quotes")
        elif c == "%":
            if i + 1 < len(s) and s[i + 1] == "%":
                i += 1
            else:
                raise SystemExit("field code inside the program path")
        out.append(c)
        i += 1
    raise SystemExit("unterminated quote in Exec=")


def main() -> None:
    with open(sys.argv[1], encoding="utf-8") as f:
        for line in f:
            if line.startswith("Exec="):
                print(first_argument(line[len("Exec="):].rstrip("\n")))
                return
    raise SystemExit("no Exec= line")


if __name__ == "__main__":
    main()
