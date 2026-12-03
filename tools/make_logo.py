#!/usr/bin/env python3
"""Draws the Norse Vecpixel wordmark as SVG with the letters converted to outlines (no font is
needed to show it).

The Norse Software house style: the first word in Germania One (navy, cream on dark backgrounds) and the
app word in Manrope at weight 600, sized to 0.92 of the first word measured on the mean of cap height and
x-height, a gap of 0.12 first-word cap heights, letter spacing 0.02 em (first word) and 0.01 em (app word),
one shared baseline. The app word has two colours: "Vec" (vector) in dark
green and "pixel" in a lighter green, laid out as ONE word (the colour changes, the spacing does
not). Colours and their reasons: docs/branding/README.md.

Usage:  python3 -I tools/make_logo.py            (writes the default files, see OUTPUTS)
        python3 -I tools/make_logo.py <out.svg> <colour first> <colour Vec> <colour pixel>
Needs fontTools and the two font files (both SIL OFL 1.1; only the outlines of the letters end up
in the files). They are looked for in $NORSE_FONTS (a folder with germaniaone/ and manrope/
inside).
"""
import os
import sys

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

FONT_DIR = os.environ.get('NORSE_FONTS', 'fonts')
NORSE_FONT = ('germaniaone', 'GermaniaOne-Regular.ttf')
WORD_FONT = ('manrope', 'Manrope[wght].ttf')
WORD_WEIGHT = 600
RATIO = 0.92     # app word size against the first word (mean of cap height and x-height)
GAP = 0.12       # between the words, in first-word cap heights
TRACK_N = 0.02   # letter spacing of the first word, in em
TRACK_M = 0.01   # letter spacing of the app word, in em
CAP = 100.0      # first-word cap height in SVG units
PAD = 0.12       # room around the letters, in cap heights

# Colours: (first word, Vec, pixel). "light" = for light backgrounds, "dark" = for dark backgrounds.
LIGHT = ('#14213d', '#1e6b3a', '#4cc26b')
DARK = ('#f2efe6', '#3ca55f', '#7ee095')

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUTPUTS = [
    (os.path.join(ROOT, d, 'norsevecpixel-logo' + suffix + '.svg'), colours)
    for d in ('assets/branding', 'docs/branding')
    for suffix, colours in (('', LIGHT), ('-dark', DARK))
]

_fonts = {}


def load(spec, wght=None):
    if spec not in _fonts:
        f = TTFont(os.path.join(FONT_DIR, *spec))
        if 'fvar' in f and wght is not None:
            f = instancer.instantiateVariableFont(f, {'wght': wght}, inplace=False)
        _fonts[spec] = f
    return _fonts[spec]


def glyph_bounds(f, ch):
    gs = f.getGlyphSet()
    g = f.getBestCmap().get(ord(ch))
    if not g:
        return None
    bp = BoundsPen(gs)
    gs[g].draw(bp)
    return bp.bounds


def metrics(f):
    """(cap height, x-height) measured on the glyphs (the OS/2 values are unreliable in display
    fonts)."""
    caps = [b[3] for b in (glyph_bounds(f, c) for c in 'NHEZ') if b]
    xs = [b[3] for b in (glyph_bounds(f, c) for c in 'xzvw') if b]
    cap = sum(caps) / len(caps)
    return cap, (sum(xs) / len(xs) if xs else cap * 0.7)


def runs(f, pieces, track):
    """Lays out `pieces` [(text, colour)] as one word: a path per piece, the ink extent
    (left, right, top, bottom) in font units, y up."""
    gs, cmap, hmtx = f.getGlyphSet(), f.getBestCmap(), f['hmtx']
    upm = f['head'].unitsPerEm
    x, out = 0.0, []
    left = right = None
    top = bottom = 0.0
    for text, colour in pieces:
        parts = []
        for ch in text:
            g = cmap[ord(ch)]
            pen = SVGPathPen(gs, ntos=lambda v: ('%.1f' % v).rstrip('0').rstrip('.'))
            gs[g].draw(TransformPen(pen, (1, 0, 0, -1, x, 0)))
            parts.append(pen.getCommands())
            bp = BoundsPen(gs)
            gs[g].draw(bp)
            if bp.bounds:
                a, b, c, d = bp.bounds
                left = x + a if left is None else min(left, x + a)
                right = x + c if right is None else max(right, x + c)
                top, bottom = max(top, d), min(bottom, b)
            x += hmtx[g][0] + track * upm
        out.append((' '.join(parts), colour))
    return out, (left, right, top, bottom)


def build(out, colours):
    fn, fm = load(NORSE_FONT), load(WORD_FONT, WORD_WEIGHT)
    capn, xn = metrics(fn)
    capm, xm = metrics(fm)
    kn = CAP / capn
    km = RATIO * ((capn + xn) / 2) * kn / ((capm + xm) / 2)
    first, (ln, rn, tn, bn) = runs(fn, [('Norse', colours[0])], TRACK_N)
    word, (lm, rm, tm, bm) = runs(fm, [('Vec', colours[1]), ('pixel', colours[2])], TRACK_M)
    xo_n = -ln * kn
    wn = (rn - ln) * kn
    xo_m = wn + GAP * CAP - lm * km
    wm = (rm - lm) * km
    total = wn + GAP * CAP + wm
    up, down = max(tn * kn, tm * km), max(-bn * kn, -bm * km)
    groups = [f'<g transform="translate({xo_n:.2f} 0) scale({kn:.5f})"><path d="{d}" fill="{c}"/></g>'
              for d, c in first]
    groups += [f'<g transform="translate({xo_m:.2f} 0) scale({km:.5f})"><path d="{d}" fill="{c}"/></g>'
               for d, c in word]
    pad = PAD * CAP
    vx, vy, vw, vh = -pad, -up - pad, total + 2 * pad, up + down + 2 * pad
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vx:.1f} {vy:.1f} {vw:.1f} {vh:.1f}" '
           f'width="{vw:.0f}" height="{vh:.0f}">\n<title>Norse Vecpixel logo</title>\n'
           + '\n'.join(groups) + '\n</svg>\n')
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, 'w') as fh:
        fh.write(svg)
    print(out, f'aspect {vw / vh:.4f}')


if __name__ == '__main__':
    if len(sys.argv) == 5:
        build(sys.argv[1], tuple(sys.argv[2:5]))
    elif len(sys.argv) == 1:
        for path, colours in OUTPUTS:
            build(path, colours)
    else:
        sys.exit(__doc__)
