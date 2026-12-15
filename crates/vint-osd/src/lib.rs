//! Shared VINT overlay typography. The host owns panel geometry and compositing.
//! Fonts are embedded at build time. Only characters missing from both static
//! Latin weights use the Windows fallback.
use fontdue::Font;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

#[cfg(windows)]
mod fallback;
#[cfg(test)]
mod tests;

pub mod mocha;
pub use mocha::{ACCENT, INK};

/// Columns still control the panel geometry and the positions of its fields.
/// The original 18-pixel line has a baseline at 14, Kumbh Sans's cap height
/// at 19 pixels per em. A digit takes exactly one column even for a narrow 1.
pub const CELL_W: u32 = 12;
const EM: f32 = 19.0;
const BASELINE: f32 = 14.0;
const LINE: f32 = 18.0;

fn face(bold: bool) -> &'static Font {
    static MEDIUM: OnceLock<Font> = OnceLock::new();
    static BOLD: OnceLock<Font> = OnceLock::new();
    let (slot, data): (_, &[u8]) = if bold {
        (
            &BOLD,
            include_bytes!("../../../assets/fonts/kumbh-sans/KumbhSans-Bold.ttf"),
        )
    } else {
        (
            &MEDIUM,
            include_bytes!("../../../assets/fonts/kumbh-sans/KumbhSans-Medium.ttf"),
        )
    };
    slot.get_or_init(|| Font::from_bytes(data, Default::default()).expect("embedded Kumbh Sans"))
}

#[derive(Clone, Copy)]
pub struct Text<'a> {
    pub column: u16,
    pub text: &'a str,
    pub colour: [u8; 3],
    pub bold: bool,
}

/// Logical columns and padding, physical output dimensions in pixels.
pub struct Grid {
    pub columns: u16,
    pub margin: u32,
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    pub char_width: fn(char) -> usize,
    pub traditional_cjk: bool,
    /// Transparent name tags have a fixed window centred over a player.
    pub centred: bool,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    c: char,
    eighths: u16,
    bold: bool,
    wide: bool,
    traditional: bool,
}

struct Glyph {
    advance: f32,
    x: i32,
    y: i32,
    width: usize,
    mask: Vec<u8>,
}

impl Glyph {
    fn new(key: Key) -> Glyph {
        let font = face(key.bold);
        let size = f32::from(key.eighths) / 8.0;
        let cell = CELL_W as f32 * size / EM;
        let mut c = key.c;
        if !font.has_glyph(c) {
            #[cfg(windows)]
            {
                let advance = if key.wide { 2.0 * cell } else { cell };
                let width = advance.round().max(1.0) as u32;
                let height = (LINE * size / EM).round().max(1.0) as u32;
                if let Some(mask) = fallback::rasterize(c, width, height, key.wide, key.traditional)
                {
                    return Glyph {
                        advance,
                        x: 0,
                        y: -(BASELINE * size / EM).round() as i32,
                        width: width as usize,
                        mask,
                    };
                }
            }
            c = '?';
        }
        let (m, mask) = font.rasterize(c, size);
        let advance = if key.c.is_ascii_digit() {
            cell
        } else if c != key.c {
            if key.wide { 2.0 * cell } else { cell }
        } else {
            m.advance_width
        };
        Glyph {
            advance,
            x: m.xmin + ((advance - m.advance_width) / 2.0).round() as i32,
            y: -m.ymin - m.height as i32,
            width: m.width,
            mask,
        }
    }
}

// Panels repaint on content changes. Reuse one coverage mask per glyph and
// physical size on the painting thread without locking or cloning per letter.
// Bound memory even with arbitrary player names, languages and DPI changes.
#[derive(Default)]
struct Cache {
    glyphs: HashMap<Key, Glyph>,
    bytes: usize,
}
thread_local! { static CACHE: RefCell<Cache> = RefCell::default(); }

impl Cache {
    fn get(&mut self, key: Key) -> &Glyph {
        if self.glyphs.len() >= 2048 || self.bytes >= 4 * 1024 * 1024 {
            self.glyphs.clear();
            self.bytes = 0;
        }
        self.glyphs.entry(key).or_insert_with(|| {
            let glyph = Glyph::new(key);
            self.bytes += glyph.mask.len();
            glyph
        })
    }
}

impl Grid {
    /// Draw a row in column order. A head row doubles the first span and
    /// places the remaining spans on its baseline.
    pub fn paint<'a>(
        &self,
        row: Range<u32>,
        head: bool,
        spans: impl Iterator<Item = Text<'a>>,
        mut put: impl FnMut(usize, [u8; 3], u8),
    ) {
        let px = |x: u32| (x as f32 * self.scale).round() as i32;
        let y0 = px(row.start).max(0);
        let y1 = px(row.end).min(self.height as i32);
        let baseline = px(row.start + row.len() as u32 / 2 + if head { 10 } else { 5 });
        let mut fields = spans.enumerate().peekable();
        CACHE.with_borrow_mut(|cache| {
            while let Some((index, span)) = fields.next() {
                let limit = fields
                    .peek()
                    .map_or(self.columns, |(_, next)| next.column.min(self.columns));
                if span.column >= limit || span.text.is_empty() {
                    continue;
                }
                let big = if head && index == 0 { 2 } else { 1 };
                let bold = span.bold || big == 2;
                let font = face(bold);
                let x0 = px(self.margin + CELL_W * u32::from(span.column)).max(0);
                let x1 = px(self.margin + CELL_W * u32::from(limit)).min(self.width as i32);
                if x0 >= x1 || y0 >= y1 {
                    continue;
                }
                // Respect the caller's cell truncation. Inside the field use
                // natural advances, fitting wide words before the next field.
                let mut used = usize::from(span.column);
                let mut bytes = 0;
                let mut advance = 0.0;
                let mut ascent = BASELINE;
                let mut descent = LINE - BASELINE;
                for c in span.text.chars() {
                    let cells = (self.char_width)(c);
                    if used + cells * big > usize::from(limit) {
                        break;
                    }
                    used += cells * big;
                    bytes += c.len_utf8();
                    if c.is_ascii_digit() || !font.has_glyph(c) {
                        advance += cells as f32 * CELL_W as f32;
                    } else {
                        let m = font.metrics(c, EM);
                        advance += m.advance_width;
                        ascent = ascent.max(m.bounds.ymin + m.bounds.height);
                        descent = descent.max(-m.bounds.ymin);
                    }
                }
                if advance <= 0.0 {
                    continue;
                }
                let right = span.column != 0 && used == usize::from(self.columns);
                let scale = (self.scale * big as f32)
                    .min((x1 - x0) as f32 / advance)
                    .min((y1 - y0) as f32 / (ascent + descent));
                let eighths = (scale * EM * 8.0).floor().max(1.0) as u16;
                let actual = f32::from(eighths) / (EM * 8.0);
                let slack = ((x1 - x0) as f32 - advance * actual).max(0.0);
                let mut pen = x0 as f32
                    + if self.centred {
                        slack / 2.0
                    } else if right {
                        slack
                    } else {
                        0.0
                    };
                // Tall accents can use the small amount of extra space in
                // compact rows without bleeding into the adjacent row.
                let base = baseline
                    .max(y0 + (ascent * actual).round() as i32)
                    .min(y1 - (descent * actual).round() as i32);
                let wordmark = span.bold && span.text.starts_with("VINT ") && span.colour == ACCENT;
                for (letter, c) in span.text[..bytes].chars().enumerate() {
                    let wide = (self.char_width)(c) == 2;
                    let glyph = cache.get(Key {
                        c,
                        eighths,
                        bold,
                        wide,
                        traditional: wide && self.traditional_cjk,
                    });
                    let left = pen.round() as i32 + glyph.x;
                    let top = base + glyph.y;
                    pen += glyph.advance;
                    if glyph.width == 0 {
                        continue;
                    }
                    let start = (x0 - left).max(0) as usize;
                    let end = glyph.width.min((x1 - left).max(0) as usize);
                    if start >= end {
                        continue;
                    }
                    for (dy, line) in glyph.mask.chunks_exact(glyph.width).enumerate() {
                        let y = top + dy as i32;
                        if y < y0 || y >= y1 {
                            continue;
                        }
                        let at = y as usize * self.width as usize + (left + start as i32) as usize;
                        for (dx, &alpha) in line[start..end].iter().enumerate() {
                            if alpha != 0 {
                                let ink = if wordmark && letter < 4 {
                                    mocha::wordmark(letter, start + dx, glyph.width)
                                } else {
                                    span.colour
                                };
                                put(at + dx, ink, alpha);
                            }
                        }
                    }
                }
            }
        });
    }

    /// Source-over blending for opaque RGB panels, before the host's output encoding.
    pub fn rgb<'a>(
        &self,
        pixels: &mut [[u8; 3]],
        row: Range<u32>,
        head: bool,
        spans: impl Iterator<Item = Text<'a>>,
    ) {
        self.paint(row, head, spans, |at, colour, alpha| {
            let a = u16::from(alpha);
            let bg = pixels[at];
            pixels[at] = std::array::from_fn(|i| {
                ((u16::from(bg[i]) * (255 - a) + u16::from(colour[i]) * a + 127) / 255) as u8
            });
        });
    }
}
