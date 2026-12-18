#!/usr/bin/env python3
"""Cut Noto Color Emoji into ytnative's colour emoji pack, `crates/app/pkg/appfont-emoji-color.bin`.

The television's SDL2_ttf has no colour-font support and no shaper, so the text renderer
(`vendor/plx/rust-modules/gfx/src/text.rs`, `color_emoji`) draws colour emoji from this pack
itself: every emoji and emoji sequence of the font (flags, keycaps, ZWJ sequences), each as one
square WebP picture, looked up by its codepoints. The skin-tone variants are left out (they would
more than double the pack): the renderer drops the tone modifiers and draws the plain emoji, as
the monochrome face always did.

    python3 tools/cut-noto-color-emoji.py NotoColorEmoji.ttf crates/app/pkg/appfont-emoji-color.bin

NotoColorEmoji.ttf: https://github.com/googlefonts/noto-emoji (2D/fonts, SIL OFL 1.1).
Needs fontTools and Pillow (with WebP).

Format (little endian):
    b"PXEMOJI1", u16 cell (px), u32 count,
    count x (u8 n, n x u32 codepoints, u32 offset, u32 len), sorted by codepoints,
    then the pictures; offset counts from the start of the pictures.
Keys leave out the variation selectors U+FE0E/U+FE0F (the renderer drops them before looking up).
"""
import io
import struct
import sys

from fontTools.ttLib import TTFont
from PIL import Image

CELL = 48
QUALITY = 85
VS = (0xFE0E, 0xFE0F)
TONES = range(0x1F3FB, 0x1F400)


def sequences(font):
    """(codepoints, glyph name) for every emoji the font draws: its cmap, then its ligatures."""
    cmap = font.getBestCmap()
    rev = {}
    for cp, g in cmap.items():
        rev.setdefault(g, cp)
    out = {}
    for cp, g in cmap.items():
        if cp not in VS:
            out[(cp,)] = g
    gsub = font["GSUB"].table
    for lookup in gsub.LookupList.Lookup:
        for st in lookup.SubTable:
            if st.LookupType == 7:
                st = st.ExtSubTable
            if getattr(st, "LookupType", None) != 4:
                continue
            for first, ligs in st.ligatures.items():
                for lig in ligs:
                    names = [first] + list(lig.Component)
                    if any(n not in rev for n in names):
                        continue
                    key = tuple(rev[n] for n in names if rev[n] not in VS)
                    if key:
                        out.setdefault(key, lig.LigGlyph)
    return out


def picture(png):
    im = Image.open(io.BytesIO(png)).convert("RGBA")
    # Square, centred, then down to the cell.
    side = max(im.size)
    sq = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    sq.paste(im, ((side - im.width) // 2, (side - im.height) // 2))
    sq = sq.resize((CELL, CELL), Image.LANCZOS)
    buf = io.BytesIO()
    sq.save(buf, "WEBP", quality=QUALITY, alpha_quality=90, method=6)
    return buf.getvalue()


def main(src, dst):
    font = TTFont(src)
    strikes = font["CBDT"].strikeData
    bitmaps = {}
    for strike in strikes:
        for name, bm in strike.items():
            bitmaps.setdefault(name, bm)
    entries = []
    for key, g in sorted(sequences(font).items()):
        bm = bitmaps.get(g)
        if bm is None or not hasattr(bm, "imageData"):
            continue
        if len(key) > 1 and any(cp in TONES for cp in key):
            continue
        entries.append((key, picture(bm.imageData)))
    head = bytearray(b"PXEMOJI1")
    head += struct.pack("<HI", CELL, len(entries))
    blob = bytearray()
    for key, data in entries:
        head += struct.pack("<B", len(key)) + struct.pack("<%dI" % len(key), *key)
        head += struct.pack("<II", len(blob), len(data))
        blob += data
    with open(dst, "wb") as f:
        f.write(head + blob)
    print(f"{len(entries)} emoji, {len(head) + len(blob)} bytes, cell {CELL} px")


if __name__ == "__main__":
    main(*sys.argv[1:3])
