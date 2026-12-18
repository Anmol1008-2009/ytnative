//! ytnative: colour emoji, drawn from the pack `appfont-emoji-color.bin`
//! (`tools/cut-noto-color-emoji.py`, Noto Color Emoji).
//!
//! The television's SDL2_ttf has no colour-font support and no shaper: the monochrome face drew
//! emoji as outlines tinted like the text, a flag as its two letters ("D E" for 🇩🇪) and a ZWJ
//! sequence as its parts. The pack holds every emoji and emoji sequence of Noto Color Emoji as one
//! picture each, looked up by its codepoints, and the text renderer paints them itself:
//!
//! * [`Pack::clusters`] cuts an emoji run into the sequences the pack has (longest first);
//! * `text::run_text` writes each as one marker character, [`marker`] (U+F0000 + its entry), so a
//!   run's text says which picture goes where, also after right-to-left reordering;
//! * for SDL2_ttf (measuring and drawing) a marker is the monochrome face's 😀 ([`ttf_text`]): every
//!   glyph of that face has the same advance, so a colour emoji takes exactly the room the
//!   monochrome one took, and widths, eliding and wrapping are unchanged;
//! * `text::render_runs` then paints the picture over that glyph's box ([`paint`]), in colour.
//!   The text shaders keep the tint for text, whose pixels are pure white, and show the texture's
//!   own colour elsewhere; a picture's pixels are kept just off white ([`OFF_WHITE`]).
//!
//! The skin-tone variants are not in the pack (they would more than double it): their modifiers
//! are dropped and the plain emoji drawn, as the monochrome face always did.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The pack, beside the binary like the fonts.
pub const PACK_FILE: &str = "appfont-emoji-color.bin";

/// The first marker codepoint (Supplementary Private Use Area-A): entry `i` is `MARKER + i`.
pub const MARKER: u32 = 0xF0000;

/// The brightest a picture's pixel may be in all three channels: pure white is the text's (the
/// shaders tint it), so a white part of an emoji is drawn a shade under it.
pub const OFF_WHITE: u8 = 250;

/// Codepoints left out of the lookup: the variation selectors and the skin-tone modifiers.
fn ignored(cp: u32) -> bool {
    matches!(cp, 0xFE0E | 0xFE0F | 0x1F3FB..=0x1F3FF)
}

/// One piece of an emoji run.
#[derive(Debug, PartialEq)]
pub enum Cluster {
    /// A picture of the pack (its entry).
    Color(u32),
    /// A character the pack has no picture for: the monochrome face draws it.
    Mono(char),
}

pub struct Pack {
    cell: u32,
    /// codepoints (without [`ignored`]) -> entry
    index: HashMap<Vec<u32>, u32>,
    /// per entry: (offset, len) in `data`, from `blob`
    spans: Vec<(u32, u32)>,
    longest: usize,
    blob: usize,
    data: Vec<u8>,
    /// decoded pictures, RGBA `cell` x `cell`, by entry (bounded: [`DECODED_MAX`])
    decoded: Mutex<HashMap<u32, std::sync::Arc<Vec<u8>>>>,
}

const DECODED_MAX: usize = 256;

impl Pack {
    /// Reads a pack; `None` if it is not one.
    pub fn parse(data: Vec<u8>) -> Option<Pack> {
        let rd_u16 = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
        let rd_u32 = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        if data.get(..8)? != b"PXEMOJI1" {
            return None;
        }
        let cell = rd_u16(8)? as u32;
        let count = rd_u32(10)? as usize;
        let mut at = 14;
        let mut index = HashMap::with_capacity(count);
        let mut spans = Vec::with_capacity(count);
        let mut longest = 0;
        for i in 0..count {
            let n = *data.get(at)? as usize;
            at += 1;
            let key: Vec<u32> = (0..n).map(|k| rd_u32(at + 4 * k)).collect::<Option<_>>()?;
            at += 4 * n;
            spans.push((rd_u32(at)?, rd_u32(at + 4)?));
            at += 8;
            longest = longest.max(key.len());
            index.insert(key, i as u32);
        }
        let blob = at;
        if spans.iter().any(|&(o, l)| blob + o as usize + l as usize > data.len()) || cell == 0 {
            return None;
        }
        Some(Pack { cell, index, spans, longest, blob, data, decoded: Mutex::new(HashMap::new()) })
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// The entry of exactly these codepoints (variation selectors and tones ignored).
    pub fn entry(&self, s: &str) -> Option<u32> {
        let key: Vec<u32> = s.chars().map(|c| c as u32).filter(|&c| !ignored(c)).collect();
        self.index.get(&key).copied()
    }

    /// `s` (an emoji run) as the pack's pictures, longest sequence first, and what is left over.
    pub fn clusters(&self, s: &str) -> Vec<Cluster> {
        let chars: Vec<char> = s.chars().collect();
        // Positions of the characters the lookup sees.
        let kept: Vec<usize> = (0..chars.len()).filter(|&i| !ignored(chars[i] as u32)).collect();
        let mut out = Vec::new();
        let mut k = 0;
        // A lone tone modifier (nothing before it to modify) is an emoji of its own.
        if kept.is_empty() {
            return chars.iter().map(|&c| match self.index.get(&vec![c as u32]) {
                Some(&e) => Cluster::Color(e),
                None => Cluster::Mono(c),
            }).collect();
        }
        while k < kept.len() {
            let mut hit = None;
            for n in (1..=self.longest.min(kept.len() - k)).rev() {
                let key: Vec<u32> = kept[k..k + n].iter().map(|&i| chars[i] as u32).collect();
                if let Some(&e) = self.index.get(&key) {
                    hit = Some((e, n));
                    break;
                }
            }
            match hit {
                Some((e, n)) => {
                    out.push(Cluster::Color(e));
                    k += n;
                }
                None => {
                    out.push(Cluster::Mono(chars[kept[k]]));
                    k += 1;
                }
            }
        }
        out
    }

    /// Entry `e` decoded: RGBA, `cell` x `cell`, straight alpha.
    pub fn picture(&self, e: u32) -> Option<(std::sync::Arc<Vec<u8>>, u32)> {
        if let Some(p) = self.decoded.lock().ok()?.get(&e) {
            return Some((p.clone(), self.cell));
        }
        let &(o, l) = self.spans.get(e as usize)?;
        let bytes = &self.data[self.blob + o as usize..self.blob + o as usize + l as usize];
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP).ok()?.to_rgba8();
        if img.width() != self.cell || img.height() != self.cell {
            return None;
        }
        let p = std::sync::Arc::new(img.into_raw());
        if let Ok(mut d) = self.decoded.lock() {
            if d.len() >= DECODED_MAX {
                d.clear();
            }
            d.insert(e, p.clone());
        }
        Some((p, self.cell))
    }
}

/// The installed pack, read once; `None` without one (the monochrome face draws emoji then).
pub fn pack() -> Option<&'static Pack> {
    static PACK: OnceLock<Option<Pack>> = OnceLock::new();
    PACK.get_or_init(|| {
        let path = plx_base::paths::in_app_dir(PACK_FILE);
        let p = std::fs::read(&path).ok().and_then(Pack::parse);
        if p.is_none() {
            plx_base::eventlog::log(&format!("colour emoji: no pack at {}", path.display()));
        }
        p
    })
    .as_ref()
}

/// The marker character of entry `e`.
pub fn marker(e: u32) -> char {
    char::from_u32(MARKER + e).unwrap_or('\u{FFFD}')
}

/// The entry a marker character stands for.
pub fn entry_of(c: char) -> Option<u32> {
    (c as u32).checked_sub(MARKER).filter(|&e| e < 0xFFFE)
}

/// `s` as SDL2_ttf gets it: each marker becomes `stand_in` (a glyph of the monochrome face with
/// the face's one emoji advance).
pub fn ttf_text(s: &str, stand_in: char) -> std::borrow::Cow<'_, str> {
    if !s.chars().any(|c| entry_of(c).is_some()) {
        return std::borrow::Cow::Borrowed(s);
    }
    s.chars().map(|c| if entry_of(c).is_some() { stand_in } else { c }).collect::<String>().into()
}

/// Paints `pic` (RGBA `cell` x `cell`, straight alpha) into the RGBA buffer `out` (`stride` bytes a
/// row, `h` rows) as a square of `side` px at (`x`, `y`), over the box `bx0..bx1` that is cleared
/// first (the monochrome glyph under it). Transparent pixels stay white (the text's colour), and a
/// pixel of the picture is never pure white ([`OFF_WHITE`]).
#[allow(clippy::too_many_arguments)]
pub fn paint(out: &mut [u8], stride: usize, h: i32, bx0: i32, bx1: i32, pic: &[u8], cell: u32, side: i32, x: i32, y: i32) {
    let w = (stride / 4) as i32;
    for row in 0..h {
        for col in bx0.max(0)..bx1.min(w) {
            let i = row as usize * stride + col as usize * 4;
            out[i..i + 4].copy_from_slice(&[255, 255, 255, 0]);
        }
    }
    if side <= 0 {
        return;
    }
    let cell = cell as i32;
    // Box filter over the source pixels each target pixel covers (premultiplied, so transparent
    // pixels do not darken the edges), bilinear-free and exact for the usual downscale.
    for ty in 0..side {
        let (dy, sy0, sy1) = (y + ty, ty * cell / side, (((ty + 1) * cell + side - 1) / side).min(cell));
        if dy < 0 || dy >= h {
            continue;
        }
        for tx in 0..side {
            let dx = x + tx;
            if dx < bx0.max(0) || dx >= bx1.min(w) {
                continue;
            }
            let (sx0, sx1) = (tx * cell / side, (((tx + 1) * cell + side - 1) / side).min(cell));
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in sy0..sy1.max(sy0 + 1) {
                for sx in sx0..sx1.max(sx0 + 1) {
                    let p = &pic[(sy * cell + sx) as usize * 4..][..4];
                    let pa = p[3] as u32;
                    r += p[0] as u32 * pa;
                    g += p[1] as u32 * pa;
                    b += p[2] as u32 * pa;
                    a += pa;
                    n += 1;
                }
            }
            if a == 0 {
                continue;
            }
            let (mut r, mut g, mut b) = ((r / a) as u8, (g / a) as u8, (b / a) as u8);
            if r.min(g).min(b) > OFF_WHITE {
                (r, g, b) = (r.min(OFF_WHITE), g.min(OFF_WHITE), b.min(OFF_WHITE));
            }
            let i = dy as usize * stride + dx as usize * 4;
            out[i..i + 4].copy_from_slice(&[r, g, b, (a / n) as u8]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_pack() -> Pack {
        // Three entries: 🇩🇪, 😀, 👨‍👩‍👧 (one 2x2 red picture each, WebP lossless).
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::WebP).unwrap();
        let keys: [&[u32]; 3] = [&[0x1F1E9, 0x1F1EA], &[0x1F468, 0x200D, 0x1F469, 0x200D, 0x1F467], &[0x1F600]];
        let mut head = b"PXEMOJI1".to_vec();
        head.extend(2u16.to_le_bytes());
        head.extend((keys.len() as u32).to_le_bytes());
        let mut blob: Vec<u8> = Vec::new();
        for k in keys {
            head.push(k.len() as u8);
            for c in k {
                head.extend(c.to_le_bytes());
            }
            head.extend((blob.len() as u32).to_le_bytes());
            head.extend((png.len() as u32).to_le_bytes());
            blob.extend(&png);
        }
        head.extend(blob);
        Pack::parse(head).unwrap()
    }

    #[test]
    fn sequences_longest_first_and_the_rest_left_mono() {
        let p = tiny_pack();
        assert_eq!(p.len(), 3);
        use Cluster::*;
        assert_eq!(p.clusters("\u{1F1E9}\u{1F1EA}"), [Color(0)], "a flag is one picture");
        assert_eq!(p.clusters("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{1F600}"), [Color(1), Color(2)]);
        // A toned or variation-selected emoji is the plain one; an unknown one stays mono.
        assert_eq!(p.clusters("\u{1F600}\u{1F3FD}\u{FE0F}\u{2764}"), [Color(2), Mono('\u{2764}')]);
        assert_eq!(p.clusters("\u{1F1E9}"), [Mono('\u{1F1E9}')], "half a flag");
        assert_eq!(p.entry("\u{1F600}\u{FE0F}"), Some(2));
    }

    /// The shipped pack: the emoji of the screenshot that started this (#flags drawn as letters).
    #[test]
    fn the_shipped_pack_has_flags_sequences_and_faces() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../crates/app/pkg").join(PACK_FILE);
        let Ok(data) = std::fs::read(&path) else {
            eprintln!("skip: no pack at {}", path.display());
            return;
        };
        let p = Pack::parse(data).expect("a pack");
        assert!(p.len() > 2000, "{}", p.len());
        for s in ["\u{1F1E9}\u{1F1EA}", "\u{1F1FA}\u{1F1F8}", "\u{1F1F5}\u{1F1F8}", "\u{1F631}", "\u{2764}\u{FE0F}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}"] {
            let e = p.entry(s).unwrap_or_else(|| panic!("{s:?} not in the pack"));
            assert!(p.picture(e).is_some(), "{s:?} decodes");
        }
        assert_eq!(p.clusters("\u{1F44D}\u{1F3FD}"), [Cluster::Color(p.entry("\u{1F44D}").unwrap())], "a toned thumb is the plain one");
    }

    #[test]
    fn markers_round_trip_and_become_the_stand_in_for_ttf() {
        assert_eq!(entry_of(marker(7)), Some(7));
        assert_eq!(entry_of('a'), None);
        assert_eq!(ttf_text(&format!("a{}b", marker(3)), 'X'), "aXb");
        assert!(matches!(ttf_text("plain", 'X'), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn a_picture_is_painted_in_colour_never_pure_white() {
        let p = tiny_pack();
        let (pic, cell) = p.picture(0).unwrap();
        assert_eq!(cell, 2);
        let (w, h) = (6usize, 4i32);
        let mut out = vec![9u8; w * 4 * h as usize];
        paint(&mut out, w * 4, h, 1, 5, &pic, cell, 2, 2, 1);
        let px = |out: &[u8], x: usize, y: usize| out[(y * w + x) * 4..][..4].to_vec();
        assert_eq!(px(&out, 2, 1)[3], 255);
        assert!(px(&out, 2, 1)[0] > 200 && px(&out, 2, 1)[1] < 30, "red");
        assert_eq!(px(&out, 1, 0), [255, 255, 255, 0], "the box is cleared");
        assert_eq!(px(&out, 0, 0), [9, 9, 9, 9], "outside the box untouched");
        let white = vec![255u8; 4 * 4];
        paint(&mut out, w * 4, h, 0, 6, &white, 2, 2, 0, 0);
        assert!(px(&out, 0, 0)[..3].iter().all(|&c| c == OFF_WHITE));
    }
}
