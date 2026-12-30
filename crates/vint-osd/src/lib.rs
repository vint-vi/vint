//! Shared VINT overlay typography. The host owns panel geometry and compositing.
//! Fonts are embedded at build time. Characters missing from the selected
//! weight use the Windows fallback, then a question mark if unavailable.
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

// Lining, tabular numerals share the body cap height and one grid cell.
// Keep the condensed face's own digits for prompts such as F10 and R3.
fn figures(bold: bool) -> &'static Font {
    static REGULAR: OnceLock<Font> = OnceLock::new();
    static EMPHASIS: OnceLock<Font> = OnceLock::new();
    let (slot, data): (_, &[u8]) = if bold {
        (
            &EMPHASIS,
            include_bytes!("../../../assets/fonts/vint-figures/VINTFigures-Bold.ttf"),
        )
    } else {
        (
            &REGULAR,
            include_bytes!("../../../assets/fonts/vint-figures/VINTFigures-Regular.ttf"),
        )
    };
    slot.get_or_init(|| Font::from_bytes(data, Default::default()).expect("embedded VINT Figures"))
}

fn display_face() -> &'static Font {
    static DISPLAY: OnceLock<Font> = OnceLock::new();
    DISPLAY.get_or_init(|| {
        Font::from_bytes(
            &include_bytes!("../../../assets/fonts/bebas-neue/BebasNeue.ttf")[..],
            Default::default(),
        )
        .expect("embedded Bebas Neue")
    })
}

impl Grid {
    /// Fit a proportional label to a physical rectangle without dropping
    /// translated text. Alignment is 0 for left, 0.5 for centre, 1 for right.
    pub fn label(
        &self,
        text: &str,
        bounds: [u32; 4],
        em: f32,
        align: f32,
        display: bool,
        mut put: impl FnMut(usize, u8),
    ) {
        let [x, y, right, bottom] = bounds;
        let right = right.min(self.width);
        let bottom = bottom.min(self.height);
        if x >= right || y >= bottom || text.is_empty() {
            return;
        }
        let font = if display { display_face() } else { face(false) };
        let advance: f32 = text
            .chars()
            .map(|c| {
                if (!display && c.is_ascii_digit()) || !font.has_glyph(c) {
                    (self.char_width)(c) as f32 * CELL_W as f32 / EM
                } else {
                    font.metrics(c, EM).advance_width / EM
                }
            })
            .sum();
        let size = em
            .min((right - x) as f32 / advance.max(0.01))
            .min((bottom - y) as f32);
        let eighths = (size * 8.).floor().max(1.) as u16;
        let actual = eighths as f32 / 8.;
        let mut pen = x as f32 + ((right - x) as f32 - advance * actual) * align;
        let baseline =
            (y.midpoint(bottom) as f32 + actual * if display { 0.35 } else { 0.28 }).round() as i32;
        CACHE.with_borrow_mut(|cache| {
            for c in text.chars() {
                let wide = (self.char_width)(c) == 2;
                let key = Key {
                    c,
                    eighths,
                    display,
                    bold: false,
                    wide,
                    traditional: wide && self.traditional_cjk,
                };
                cache.with_glyph(key, |glyph| {
                    let left = pen.round() as i32 + glyph.x;
                    pen += glyph.advance;
                    if glyph.width == 0 {
                        return;
                    }
                    for (j, line) in glyph.mask.chunks_exact(glyph.width).enumerate() {
                        let py = baseline + glyph.y + j as i32;
                        if py < y as i32 || py >= bottom as i32 {
                            continue;
                        }
                        for (i, &a) in line.iter().enumerate() {
                            let px = left + i as i32;
                            if a != 0 && px >= x as i32 && px < right as i32 {
                                put(py as usize * self.width as usize + px as usize, a);
                            }
                        }
                    }
                });
            }
        });
    }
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
    /// Logical cells per character, one for Latin and two for wide characters.
    pub char_width: fn(char) -> usize,
    pub traditional_cjk: bool,
    /// Centre each span in its field, overriding right alignment at the edge.
    pub centred: bool,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    display: bool,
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

// VINT, 2026-12-30. The native overlay owns its own glyph cache and language fallback.
/// One embedded glyph. The mask holds row-major, single-channel coverage from 0 to 255.
/// The origin is relative to the pen and baseline, in pixels, with y increasing down.
pub struct Raster {
    pub origin: [i32; 2],
    pub width: usize,
    pub mask: Vec<u8>,
    pub advance: f32,
}

/// Rasterize at an integer em size for a caller that places text by the baseline.
/// A missing letter returns None so the host can select a localised fallback face.
pub fn rasterize(c: char, em: u16, bold: bool, display: bool) -> Option<Raster> {
    let font = if display {
        display_face()
    } else if c.is_ascii_digit() {
        figures(bold)
    } else {
        face(bold)
    };
    if em == 0 || !font.has_glyph(c) {
        return None;
    }
    let g = Glyph::new(Key {
        display,
        c,
        eighths: em.checked_mul(8)?,
        bold,
        wide: false,
        traditional: false,
    });
    Some(Raster {
        origin: [g.x, g.y],
        width: g.width,
        mask: g.mask,
        advance: g.advance,
    })
}

impl Glyph {
    fn new(key: Key) -> Glyph {
        let font = if key.display {
            display_face()
        } else if key.c.is_ascii_digit() {
            figures(key.bold)
        } else {
            face(key.bold)
        };
        let size = f32::from(key.eighths) / 8.0;
        let cell = CELL_W as f32 * size / EM;
        let index = font.lookup_glyph_index(key.c);
        let (index, fixed_advance) = if index == 0 {
            // Reserve the same cells even when GDI cannot supply this glyph.
            let advance = if key.wide { 2.0 * cell } else { cell };
            #[cfg(windows)]
            {
                let width = advance.round().max(1.0) as u32;
                let height = (LINE * size / EM).round().max(1.0) as u32;
                if let Some(mask) =
                    fallback::rasterize(key.c, width, height, key.wide, key.traditional)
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
            (font.lookup_glyph_index('?'), Some(advance))
        } else {
            (
                index,
                (!key.display && key.c.is_ascii_digit()).then_some(cell),
            )
        };
        let (m, mask) = font.rasterize_indexed(index, size);
        let advance = fixed_advance.unwrap_or(m.advance_width);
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
// Bound memory across languages and DPI changes.
#[derive(Default)]
struct Cache {
    glyphs: HashMap<Key, Glyph>,
    bytes: usize,
}
thread_local! { static CACHE: RefCell<Cache> = RefCell::default(); }

impl Cache {
    const MAX_GLYPHS: usize = 2048;
    const MAX_BYTES: usize = 4 * 1024 * 1024;

    fn with_glyph(&mut self, key: Key, draw: impl FnOnce(&Glyph)) {
        if let Some(glyph) = self.glyphs.get(&key) {
            return draw(glyph);
        }
        let glyph = Glyph::new(key);
        draw(&glyph);
        // Only evict for an insertion. A single oversized mask can still
        // be drawn without displacing the cached working set.
        let bytes = glyph.mask.len();
        if bytes > Self::MAX_BYTES {
            return;
        }
        if self.glyphs.len() >= Self::MAX_GLYPHS || self.bytes + bytes > Self::MAX_BYTES {
            self.glyphs.clear();
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.glyphs.insert(key, glyph);
    }
}

impl Grid {
    /// Draw a row in column order. A head row doubles the first span and
    /// places the remaining spans on its baseline. For each covered pixel,
    /// `put` receives its row-major index, RGB ink and nonzero coverage.
    pub fn paint<'a>(
        &self,
        row: Range<u32>,
        head: bool,
        spans: impl Iterator<Item = Text<'a>>,
        mut put: impl FnMut(usize, [u8; 3], u8),
    ) {
        // Keep signed room for glyph bearings on either side of the panel.
        let px = |x: u32| i64::from((x as f32 * self.scale).round() as u32);
        let y0 = px(row.start);
        let y1 = px(row.end).min(i64::from(self.height));
        if y0 >= y1 {
            return;
        }
        let middle = row.start.midpoint(row.end);
        let baseline = px(middle.saturating_add(if head { 10 } else { 5 }));
        let edge = |column| px(self.margin.saturating_add(CELL_W * u32::from(column)));
        let mut fields = spans.enumerate().peekable();
        CACHE.with_borrow_mut(|cache| {
            while let Some((index, span)) = fields.next() {
                let limit = fields
                    .peek()
                    .map_or(self.columns, |(_, next)| next.column.min(self.columns));
                if span.column >= limit || span.text.is_empty() {
                    continue;
                }
                let x0 = edge(span.column);
                let x1 = edge(limit).min(i64::from(self.width));
                if x0 >= x1 {
                    continue;
                }
                let big = if head && index == 0 { 2 } else { 1 };
                let bold = span.bold || big == 2;
                let font = face(bold);
                // Respect the caller's cell truncation. Inside the field use
                // natural advances, fitting wide words before the next field.
                let mut used = usize::from(span.column);
                let mut bytes = 0;
                let mut advance = 0.0;
                let mut ascent = BASELINE;
                let mut descent = LINE - BASELINE;
                for c in span.text.chars() {
                    let cells = (self.char_width)(c);
                    let columns = cells.saturating_mul(big);
                    if columns > usize::from(limit) - used {
                        break;
                    }
                    used += columns;
                    bytes += c.len_utf8();
                    // Digits and missing glyphs use the host's cell width.
                    let glyph_index = if c.is_ascii_digit() {
                        0
                    } else {
                        font.lookup_glyph_index(c)
                    };
                    if glyph_index == 0 {
                        advance += cells as f32 * CELL_W as f32;
                    } else {
                        let m = font.metrics_indexed(glyph_index, EM);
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
                    .max(y0 + (ascent * actual).round() as i64)
                    .min(y1 - (descent * actual).round() as i64);
                let wordmark = span.bold && span.text.starts_with("VINT ") && span.colour == ACCENT;
                for (letter, c) in span.text[..bytes].chars().enumerate() {
                    let wide = (self.char_width)(c) == 2;
                    let key = Key {
                        display: false,
                        c,
                        eighths,
                        bold,
                        wide,
                        traditional: wide && self.traditional_cjk,
                    };
                    cache.with_glyph(key, |glyph| {
                        let left = pen.round() as i64 + i64::from(glyph.x);
                        let top = base + i64::from(glyph.y);
                        pen += glyph.advance;
                        let start = (x0 - left).max(0) as usize;
                        let end = glyph.width.min((x1 - left).max(0) as usize);
                        if start >= end {
                            return;
                        }
                        let x = (left + start as i64) as usize;
                        let shade = wordmark && letter < 4;
                        for (dy, line) in glyph.mask.chunks_exact(glyph.width).enumerate() {
                            let y = top + dy as i64;
                            if y < y0 || y >= y1 {
                                continue;
                            }
                            let at = y as usize * self.width as usize + x;
                            for (dx, &alpha) in line[start..end].iter().enumerate() {
                                if alpha == 0 {
                                    continue;
                                }
                                let ink = if shade {
                                    mocha::wordmark(letter, start + dx, glyph.width)
                                } else {
                                    span.colour
                                };
                                put(at + dx, ink, alpha);
                            }
                        }
                    });
                }
            }
        });
    }

    /// Source-over blending for opaque RGB panels, before the host's output encoding.
    /// Supply a row-major buffer covering the grid's physical width and height.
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

/// Antialiased 270-degree utilisation dial. Calls `paint` with local pixel
/// coordinates, whether the lit arc covers the pixel, and opacity. Both
/// renderers keep their own colour space and backing composition.
pub fn gauge(diameter: u32, fraction: f32, mut paint: impl FnMut(u32, u32, bool, u8)) {
    use std::f32::consts::{FRAC_PI_4, TAU};
    if !fraction.is_finite() || diameter < 4 {
        return;
    }
    let centre = diameter as f32 * 0.5;
    let weight = (diameter as f32 * 0.135).max(1.);
    let radius = centre - weight * 0.5 - 0.5;
    let sweep = TAU * 0.75;
    let end = fraction.clamp(0., 1.) * sweep;
    for y in 0..diameter {
        for x in 0..diameter {
            let dx = x as f32 + 0.5 - centre;
            let dy = y as f32 + 0.5 - centre;
            let edge = ((dx * dx + dy * dy).sqrt() - radius).abs();
            let alpha = (weight * 0.5 + 0.5 - edge).clamp(0., 1.);
            if alpha > 0. {
                // Start at 7:30 and advance clockwise to 4:30.
                let angle = (dy.atan2(dx) - 3. * FRAC_PI_4).rem_euclid(TAU);
                if angle <= sweep {
                    paint(
                        x,
                        y,
                        angle < end || end == sweep,
                        (alpha * 255.).round() as u8,
                    );
                }
            }
        }
    }
}

/// VINT panel opacity and signed perspective for elapsed seconds.
pub fn panel_motion(age: f32, closing: Option<f32>) -> (f32, f32) {
    let enter = |t: f32| 1. - (1. - (t / 0.185).clamp(0., 1.)).powi(3);
    if let Some(elapsed) = closing {
        let exit = (elapsed / 0.145).clamp(0., 1.).powi(2);
        (enter(age - elapsed) * (1. - exit), -exit)
    } else {
        let fade = enter(age);
        (fade, 1. - fade)
    }
}
