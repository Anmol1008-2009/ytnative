"""Add the combining stroke overlays U+0335 (short) and U+0336 (long) to crates/app/pkg/appfont.ttf
and appfont-bold.ttf. Titles use them as struck-through text ("A̶m̶a̶z̶i̶n̶g̶"); Inter has neither, so
each one drew as a box after its letter.

The television's SDL2_ttf has no shaper, so a mark is not placed over its letter by GPOS: like
Inter's own U+0338, the glyph has no advance and its outline lies to the LEFT of the pen, over the
letter before it. The long stroke is about as wide as a wide letter, so the strokes of neighbouring
letters join into one line.

    python tools/add-strike-marks.py        (needs fontTools; running it again changes nothing)
"""
import os
from fontTools.ttLib import TTFont
from fontTools.pens.ttGlyphPen import TTGlyphPen

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# (codepoint, glyph name, left edge, right edge) in font units (2048 per em).
MARKS = [(0x0335, 'uni0335', -950, -150), (0x0336, 'uni0336', -1400, 0)]

for name in ('appfont.ttf', 'appfont-bold.ttf'):
    path = os.path.join(ROOT, 'crates', 'app', 'pkg', name)
    font = TTFont(path)
    os2 = font['OS/2']
    y0 = os2.yStrikeoutPosition - os2.yStrikeoutSize // 2
    y1 = y0 + os2.yStrikeoutSize
    order = font.getGlyphOrder()
    added = 0
    for cp, glyph, x0, x1 in MARKS:
        if glyph in order:
            continue
        pen = TTGlyphPen(None)
        pen.moveTo((x0, y0))
        pen.lineTo((x0, y1))
        pen.lineTo((x1, y1))
        pen.lineTo((x1, y0))
        pen.closePath()
        order.append(glyph)
        font['glyf'][glyph] = pen.glyph()
        font['hmtx'][glyph] = (0, x0)
        for table in font['cmap'].tables:
            if table.isUnicode():
                table.cmap[cp] = glyph
        added += 1
    if added:
        font.setGlyphOrder(order)
        font.save(path)
    print(f'{name}: {added} glyph(s) added')
