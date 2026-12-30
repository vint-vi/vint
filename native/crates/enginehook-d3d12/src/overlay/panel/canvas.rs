// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The panel's picture on the CPU: premultiplied RGBA pixels, rounded
//! shapes with soft edges, and the embedded VINT fonts. The language-specific
//! GDI fallback remains available for missing characters via [`Ink::prefer`].

use std::collections::HashMap;

use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET, DeleteDC, DeleteObject,
    FIXED, GDI_ERROR, GGI_MARK_NONEXISTING_GLYPHS, GGO_GRAY8_BITMAP, GGO_METRICS, GLYPHMETRICS, GetGlyphIndicesW, GetGlyphOutlineW, HDC, HFONT,
    HGDIOBJ, MAT2, OUT_TT_PRECIS, SelectObject,
};
use windows::core::{PCWSTR, w};

/// A colour: `0xRRGGBB` and its share of cover.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint(pub u32, pub f32);

/// A rectangle in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The picture under construction.
#[derive(Default)]
pub struct Canvas {
    /// The rows [`Canvas::fill`] and [`Canvas::text`] may touch.
    clip: (usize, usize),
    pub width: usize,
    pub height: usize,
    /// Rows from the top, `0xAABBGGRR`, premultiplied.
    pub pixels: Vec<u32>,
}

impl Canvas {
    /// An empty picture of this size, in the memory of the last one.
    pub fn start(&mut self, width: usize, height: usize) {
        (self.width, self.height) = (width, height);
        self.pixels.clear();
        enginehook_telemetry::zeroed!(CANVAS, width * height * 4, self.pixels.resize(width * height, 0));
        self.clip = (0, height);
    }

    /// Shapes and text from now on only between these rows; `None`: all.
    pub fn clip(&mut self, rows: Option<(usize, usize)>) {
        let (from, to) = rows.unwrap_or((0, self.height));
        self.clip = (from.min(self.height), to.min(self.height));
    }

    /// Lays `paint` over a pixel, `cover` (0 to 1) of it.
    fn blend(pixel: &mut u32, paint: Paint, cover: f32) {
        let a = (paint.1 * cover * 256.0) as u32;
        if a == 0 {
            return;
        }
        let a = a.min(256);
        let (r, g, b) = (paint.0 >> 16 & 0xFF, paint.0 >> 8 & 0xFF, paint.0 & 0xFF);
        let source = [r, g, b, 0xFF];
        let mut out = 0;
        for (i, s) in source.into_iter().enumerate() {
            let below = *pixel >> (8 * i) & 0xFF;
            out |= ((s * a + below * (256 - a) + 128) >> 8).min(0xFF) << (8 * i);
        }
        *pixel = out;
    }

    /// Lays `paint` over a run of pixels, the same `cover` of each.
    fn cover(run: &mut [u32], paint: Paint, cover: f32) {
        let a = ((paint.1 * cover * 256.0) as u32).min(256);
        let (red_blue, green) = ((paint.0 >> 16 & 0xFF | (paint.0 & 0xFF) << 16) * a, (paint.0 >> 8 & 0xFF | 0xFF_0000) * a);
        for pixel in run {
            // Two channels at a time, each with eight bits of room.
            let rb = (*pixel & 0x00FF_00FF) * (256 - a);
            let ga = (*pixel >> 8 & 0x00FF_00FF) * (256 - a);
            let rb = red_blue.wrapping_add(rb).wrapping_add(0x0080_0080) >> 8 & 0x00FF_00FF;
            let ga = green.wrapping_add(ga).wrapping_add(0x0080_0080) & 0xFF00_FF00;
            *pixel = rb | ga;
        }
    }

    /// Fills `area` with corners of radius `r`; fractions of a pixel are
    /// covered in part.
    pub fn fill(&mut self, area: Area, r: f32, paint: Paint) {
        let Area { x, y, w, h } = area;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = r.min(w / 2.0).min(h / 2.0);
        let (half_w, half_h) = (w / 2.0, h / 2.0);
        let (cx, cy) = (x + half_w, y + half_h);
        let columns = x.floor().max(0.0) as usize..((x + w).ceil().max(0.0) as usize).min(self.width);
        for row in (y.floor().max(0.0) as usize).max(self.clip.0)..((y + h).ceil().max(0.0) as usize).min(self.clip.1) {
            let line = &mut self.pixels[row * self.width..][..self.width];
            let dy = (row as f32 + 0.5 - cy).abs() - (half_h - r);
            // Between the corners the cover is one value: most of a panel.
            let (from, to) = (((x + r).ceil().max(0.0) as usize + 1).min(columns.end), ((x + w - r).floor().max(0.0) as usize).min(columns.end));
            let middle = if from < to { from..to } else { 0..0 };
            Self::cover(&mut line[middle.clone()], paint, (0.5 - (dy - r)).clamp(0.0, 1.0));
            for column in columns.clone().filter(|column| !middle.contains(column)) {
                let dx = (column as f32 + 0.5 - cx).abs() - (half_w - r);
                // The distance to the edge, outside positive.
                let out = if dx > 0.0 && dy > 0.0 { dx.hypot(dy) - r } else { dx.max(dy) - r };
                Self::blend(&mut line[column], paint, (0.5 - out).clamp(0.0, 1.0));
            }
        }
    }

    /// Draw the shared VINT radial meter through the same premultiplied blend
    /// as glyphs. The caller prints the unclamped value independently.
    pub fn gauge(&mut self, at: (usize, usize), diameter: u32, fraction: f32, active: Paint, track: Paint) {
        vint_osd::gauge(diameter, fraction, |x, y, lit, cover| {
            let (x, y) = (at.0 + x as usize, at.1 + y as usize);
            if x < self.width && y >= self.clip.0 && y < self.clip.1 {
                let colour = if lit { active } else { track };
                Self::blend(&mut self.pixels[y * self.width + x], colour, f32::from(cover) / 255.0);
            }
        });
    }

    /// A curve over `area`: `heights` holds one share of the area's height
    /// per pixel column. The line is `thick` pixels, the ground under it
    /// fades to nothing at the bottom.
    pub fn curve(&mut self, area: Area, heights: &[f32], thick: f32, line: Paint, ground: Paint) {
        let left = area.x.round() as usize;
        let at = |i: usize| area.y + area.h * (1.0 - heights[i].clamp(0.0, 1.0));
        for i in 0..heights.len().min(area.w as usize) {
            let column = left + i;
            if column >= self.width || !heights[i].is_finite() {
                continue;
            }
            // The line covers half the way to each neighbour, so a spike
            // stays one unbroken stroke.
            let mut span = (at(i), at(i));
            for other in [i.checked_sub(1), (i + 1 < heights.len()).then_some(i + 1)].into_iter().flatten() {
                if heights[other].is_finite() {
                    let middle = (at(i) + at(other)) / 2.0;
                    span = (span.0.min(middle), span.1.max(middle));
                }
            }
            let (top, bottom) = (span.0 - thick / 2.0, span.1 + thick / 2.0);
            let end = area.y + area.h;
            for row in top.floor().max(0.0) as usize..(end.ceil() as usize).min(self.height) {
                let y = row as f32;
                let pixel = &mut self.pixels[row * self.width + column];
                let under = ((y + 1.0).min(end) - y.max(at(i))).clamp(0.0, 1.0);
                let fade = 1.0 - 0.75 * ((y - area.y) / area.h).clamp(0.0, 1.0);
                Self::blend(pixel, ground, under * fade);
                Self::blend(pixel, line, ((y + 1.0).min(bottom) - y.max(top)).clamp(0.0, 1.0));
            }
        }
    }

    /// Draws `text` with its left end at `x` and its baseline at `y`.
    pub fn text(&mut self, ink: &mut Ink, face: Face, x: f32, y: f32, text: &str, paint: Paint) {
        let mut place = x * SHARP as f32;
        let base = y.round() as i32;
        for c in text.chars() {
            let glyph = ink.glyph(face, c);
            if let Some(g) = &glyph.vint {
                let left = (place / SHARP as f32).round() as i32 + g.origin[0];
                for (row, line) in g.mask.chunks_exact(g.width.max(1)).enumerate() {
                    let py = base + g.origin[1] + row as i32;
                    if py < self.clip.0 as i32 || py >= self.clip.1 as i32 {
                        continue;
                    }
                    for (column, &cover) in line.iter().enumerate() {
                        let px = left + column as i32;
                        if cover != 0 && px >= 0 && (px as usize) < self.width {
                            Self::blend(&mut self.pixels[py as usize * self.width + px as usize], paint, f32::from(cover) / 255.0);
                        }
                    }
                }
                place += glyph.advance;
                continue;
            }
            // The pen stands on quarters of a pixel, so letters keep the
            // font's own distances at any size.
            let first = place.round() as i32 + glyph.left;
            let pen = first.div_euclid(SHARP);
            let phase = first.rem_euclid(SHARP) as usize;
            for row in 0..glyph.height {
                let py = base - glyph.top + row as i32;
                if py < self.clip.0 as i32 || py >= self.clip.1 as i32 {
                    continue;
                }
                let quarters = &glyph.cover[row * glyph.width..][..glyph.width];
                for column in 0..(glyph.width + phase).div_ceil(SHARP as usize) {
                    let px = pen + column as i32;
                    let from = column * SHARP as usize;
                    let cover: u32 = (from.saturating_sub(phase)..(from + SHARP as usize).saturating_sub(phase).min(glyph.width))
                        .map(|quarter| u32::from(quarters[quarter]))
                        .sum();
                    if cover != 0 && px >= 0 && (px as usize) < self.width {
                        let pixel = &mut self.pixels[py as usize * self.width + px as usize];
                        Self::blend(pixel, paint, cover as f32 / (64 * SHARP) as f32);
                    }
                }
            }
            place += glyph.advance;
        }
    }
}

/// A size in pixels (of the letters' box, `m` square) and whether it is the
/// heavier cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    pub px: u16,
    pub strong: bool,
    pub display: bool,
}

/// Glyph columns to a pixel.
const SHARP: i32 = 4;
/// The size the font's distances are read at.
const EXACT: i32 = 2048;

/// One glyph: its box from the pen and the baseline, and 0 to 64 of cover for
/// each of its columns, [`SHARP`] to a pixel. Distances along the line are in
/// columns.
#[derive(Default)]
struct Glyph {
    vint: Option<vint_osd::Raster>,
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    advance: f32,
    cover: Vec<u8>,
}

/// The font's glyphs made so far. Used on the thread that made it.
pub struct Ink {
    dc: HDC,
    /// By size and cut, and which font: 0 the interface font, then
    /// [`Ink::others`] from 1.
    fonts: HashMap<(Face, u8), HFONT>,
    /// The two cuts at [`EXACT`], for the distances, by font likewise.
    exact: HashMap<(bool, u8), HFONT>,
    glyphs: HashMap<(Face, char), Glyph>,
    /// The fonts asked when the interface font lacks a character, by name
    /// (UTF-16 with its end), in the order they are asked.
    others: Vec<Vec<u16>>,
    /// The font of each character that was looked for.
    homes: HashMap<char, u8>,
}

/// The first character the interface font may lack: below it are Latin,
/// Greek and Cyrillic, which it has.
const MAY_LACK: char = '\u{1100}';

/// GDI gave no drawing context.
pub const INK_REFUSED: &str = "overlay-panel-font";

impl Ink {
    pub fn new() -> Result<Ink, &'static str> {
        // SAFETY: a memory context of the screen's kind, deleted on drop.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.is_invalid() {
            return Err(INK_REFUSED);
        }
        Ok(Ink { dc, fonts: HashMap::new(), exact: HashMap::new(), glyphs: HashMap::new(), others: Vec::new(), homes: HashMap::new() })
    }

    /// Names the fonts that give the characters the interface font lacks, the
    /// first that has one giving it. The same names again change nothing;
    /// other names forget every glyph.
    pub fn prefer(&mut self, names: &[&str]) {
        let others: Vec<Vec<u16>> = names.iter().map(|name| name.encode_utf16().chain([0]).collect()).collect();
        if others == self.others {
            return;
        }
        self.clear();
        self.homes.clear();
        for (_, font) in self.exact.drain() {
            // SAFETY: a font made here; see `clear`.
            let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
        }
        self.others = others;
    }

    /// The font that has `c`: asked once for each character.
    fn home(&mut self, c: char) -> u8 {
        if c < MAY_LACK || self.others.is_empty() {
            return 0;
        }
        if let Some(home) = self.homes.get(&c) {
            return *home;
        }
        let mut units = [0u16; 2];
        // Outside the first plane GDI's outline call has no glyph by character.
        let home = if c.encode_utf16(&mut units).len() != 1 {
            Some(0)
        } else {
            (0..=self.others.len() as u8).find(|font| self.has(*font, units[0]))
        };
        let home = home.unwrap_or(0);
        self.homes.insert(c, home);
        home
    }

    /// Whether no font here has `c`: it would draw as an empty box.
    pub fn lacks(&mut self, c: char) -> bool {
        if c < MAY_LACK {
            return false;
        }
        let mut units = [0u16; 2];
        if c.encode_utf16(&mut units).len() != 1 {
            return true;
        }
        !(0..=self.others.len() as u8).any(|font| self.has(font, units[0]))
    }

    fn has(&mut self, font: u8, unit: u16) -> bool {
        let exact = self.exact_font(false, font);
        let (units, mut index) = ([unit, 0], 0u16);
        // SAFETY: a live context and font; one character in, one index out.
        unsafe {
            SelectObject(self.dc, HGDIOBJ(exact.0));
            GetGlyphIndicesW(self.dc, PCWSTR(units.as_ptr()), 1, &mut index, GGI_MARK_NONEXISTING_GLYPHS) != GDI_ERROR as u32 && index != 0xFFFF
        }
    }

    fn exact_font(&mut self, strong: bool, font: u8) -> HFONT {
        let others = &self.others;
        *self.exact.entry((strong, font)).or_insert_with(|| make_font(EXACT, strong, font.checked_sub(1).map(|other| others[usize::from(other)].as_slice())))
    }

    /// Forgets every glyph: the sizes change with the output.
    pub fn clear(&mut self) {
        self.glyphs.clear();
        for (_, font) in self.fonts.drain() {
            // SAFETY: a font made here; the context holds the last one it was
            // given, whose deletion then waits for the context's.
            let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
        }
    }

    fn glyph(&mut self, face: Face, c: char) -> &Glyph {
        if !self.glyphs.contains_key(&(face, c)) {
            if let Some(g) = vint_osd::rasterize(c, face.px, face.strong, face.display) {
                let glyph = Glyph { advance: g.advance * SHARP as f32, vint: Some(g), ..Glyph::default() };
                self.glyphs.insert((face, c), glyph);
                return &self.glyphs[&(face, c)];
            }
            let home = self.home(c);
            let exact = self.exact_font(face.strong, home);
            let Ink { dc, fonts, glyphs, others, .. } = self;
            let name = home.checked_sub(1).map(|other| others[usize::from(other)].as_slice());
            let font = *fonts.entry((face, home)).or_insert_with(|| make_font(i32::from(face.px), face.strong, name));
            let mut glyph = outline(*dc, font, c);
            glyph.advance = advance(*dc, exact, c) * f32::from(face.px) * SHARP as f32;
            glyphs.insert((face, c), glyph);
        }
        &self.glyphs[&(face, c)]
    }

    /// The width of `text` in pixels.
    pub fn width(&mut self, face: Face, text: &str) -> f32 {
        text.chars().map(|c| self.glyph(face, c).advance).sum::<f32>() / SHARP as f32
    }
}

impl Drop for Ink {
    fn drop(&mut self) {
        // SAFETY: the context made in `new`; the fonts go after it.
        let _ = unsafe { DeleteDC(self.dc) };
        self.clear();
        for (_, font) in self.exact.drain() {
            // SAFETY: a font made here, deleted once.
            let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
        }
    }
}

/// The interface font, or the one called `other` (UTF-16 with its end).
fn make_font(px: i32, strong: bool, other: Option<&[u16]>) -> HFONT {
    // By its own name: GDI makes no heavier cut for a scaled outline.
    let (weight, name) = match (other, strong) {
        (Some(name), true) => (700, PCWSTR(name.as_ptr())),
        (Some(name), false) => (400, PCWSTR(name.as_ptr())),
        (None, true) => (600, w!("Segoe UI Semibold")),
        (None, false) => (400, w!("Segoe UI")),
    };
    // SAFETY: plain values and names that end with a zero and outlive the
    // call. Where the font is missing Windows gives its nearest one.
    unsafe {
        CreateFontW(
            -px, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY, 0, name,
        )
    }
}

/// How far `c` moves the pen, for letters one pixel high.
fn advance(dc: HDC, exact: HFONT, c: char) -> f32 {
    let one = FIXED { fract: 0, value: 1 };
    let same = MAT2 { eM11: one, eM22: one, ..Default::default() };
    let mut metrics = GLYPHMETRICS::default();
    // SAFETY: a live context and font; only the measures are asked.
    let answer = unsafe {
        SelectObject(dc, HGDIOBJ(exact.0));
        GetGlyphOutlineW(dc, u32::from(c), GGO_METRICS, &mut metrics, 0, None, &same)
    };
    if answer == GDI_ERROR as u32 { 0.0 } else { f32::from(metrics.gmCellIncX) / EXACT as f32 }
}

fn outline(dc: HDC, font: HFONT, c: char) -> Glyph {
    let one = FIXED { fract: 0, value: 1 };
    let same = MAT2 { eM11: FIXED { fract: 0, value: SHARP as i16 }, eM22: one, ..Default::default() };
    let mut metrics = GLYPHMETRICS::default();
    let code = u32::from(c);
    // SAFETY: a live context and font; the first call asks the size, the
    // second writes at most that many bytes into `cover`.
    unsafe {
        SelectObject(dc, HGDIOBJ(font.0));
        let bytes = GetGlyphOutlineW(dc, code, GGO_GRAY8_BITMAP, &mut metrics, 0, None, &same);
        if bytes == GDI_ERROR as u32 {
            return Glyph::default();
        }
        let mut glyph = Glyph {
            left: metrics.gmptGlyphOrigin.x,
            top: metrics.gmptGlyphOrigin.y,
            ..Default::default()
        };
        if bytes == 0 {
            return glyph;
        }
        let mut rows = vec![0u8; bytes as usize];
        if GetGlyphOutlineW(dc, code, GGO_GRAY8_BITMAP, &mut metrics, bytes, Some(rows.as_mut_ptr().cast()), &same) == GDI_ERROR as u32 {
            return glyph;
        }
        (glyph.width, glyph.height) = (metrics.gmBlackBoxX as usize, metrics.gmBlackBoxY as usize);
        // Rows are padded to four bytes.
        let pitch = glyph.width.next_multiple_of(4);
        if rows.len() < pitch * glyph.height {
            (glyph.width, glyph.height) = (0, 0);
            return glyph;
        }
        glyph.cover = rows.chunks(pitch).take(glyph.height).flat_map(|row| row[..glyph.width].iter().copied()).collect();
        glyph
    }
}
