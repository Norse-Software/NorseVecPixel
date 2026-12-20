# Scripts and plugin commands

## Scripts

Plugins > Scripts opens a window where you write a small script, check it and run it. A script
automates what you would otherwise click: it calls the program's own commands (the same ones
agents use, listed under [Agents](topic:agent-api)) and can use variables, loops and conditions.
Nothing needs to be compiled and nothing outside the program is reached: a script can only do
what those commands do.

A script is JSON: a list of steps.

```
[
  {"name": "doc_describe", "as": "doc"},
  {"for": "i", "from": 0, "to": 4, "do": [
    {"name": "shape_add", "args": {"kind": "star", "name": "Star ${i + 1}",
      "rect": ["=40 + i * 90", 40, 70, 70], "fill": "=hex(255, 60 + i * 40, 40)"}}
  ]},
  {"print": "Made 5 stars on ${doc.width} x ${doc.height}"}
]
```

The steps:

- **A command**: `{"name": "shape_add", "args": {...}}`. Add `"as": "x"` to keep its answer
  in the variable x, and `"try": true` to go on when it fails (x then holds `ok` and `error`).
- `{"let": {"x": 10, "label": "Star ${x}"}}` gives variables a value.
- `{"if": "x > 3", "then": [...], "else": [...]}`.
- `{"for": "i", "from": 1, "to": 10, "do": [...]}` counts (both ends included; `"step"` too),
  `{"for": "item", "in": "list", "do": [...]}` goes through a list.
- `{"while": "n < 10", "do": [...]}`, `{"break": true}`, `{"continue": true}`.
- `{"print": ...}` writes a line in the output, `{"fail": "why"}` stops the script.

In command arguments and `let`, a text that starts with `=` is calculated (`"=i * 20 + 5"`) and
`${...}` inside a text is replaced by its value (`"Star ${i}"`). In `if`, `while`, `from`, `to`
and `in` a text is always calculated. Write `==` at the start for a plain `=`.

Calculations know numbers, texts, lists, `true`, `false` and `null`, the usual `+ - * / %`,
comparisons, `and`, `or`, `not`, `list[2]`, `answer.field`, and the functions `len`, `abs`,
`floor`, `ceil`, `round`, `sqrt`, `sin`, `cos`, `atan2`, `pi`, `min`, `max`, `str`, `num`,
`int`, `range`, `keys`, `contains`, `join`, `split`, `append`, `get`, `hex` (a colour from red,
green and blue), `rand` (a number from 0 to 1 that only depends on the numbers you give it, so
a script does the same every time), `upper` and `lower`.

### Safe by design

- A run is **one undo step**. When it fails or you press **Stop**, everything it did is undone
  (switch "Undo everything when it fails or is stopped" off to keep it).
- The **Allowed** ticks say which kinds of commands scripts may use; looking at the document is
  always allowed. Opening and saving files and AI services are off until you tick them.
- A script is stopped after 5 million steps, 100 000 commands or ten minutes, and when its
  variables would hold more than 64 MB.
- Scripts are kept in `~/.config/norsevecpixel/scripts/` as plain `.json` files.

Agents run scripts with `script_run`, and `norsevecpixel --run file.json` runs a script without a
window.

## Plugin commands that use the program's commands

A plugin made for interface version 2 can ask, for one of its commands, to be given the pixels of
the selected layer, the selection or the contents of the selected layers, and can answer with
commands of the program to run (for example a shape for every star of a ring). Those commands run
only with the permissions you ticked for that plugin in Window > Plugins, under "Its commands
may"; nothing is allowed until you tick it. Everything the command does is one undo step, and if
one of its commands fails nothing is changed.
