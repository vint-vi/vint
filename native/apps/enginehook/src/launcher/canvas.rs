//! The picture the window shows, drawn off screen: boxes with round corners
//! straight into the pixels (GDI's have hard edges) and GDI text over them.
//! Everything outside this file is in units of 1/96 inch; the scale is here.

use std::collections::HashMap;
use std::f32::consts::TAU;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi as gdi;
use windows_sys::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON};

use super::palette::Colour;

/// A box in units of 1/96 inch: left, top, width, height.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    pub const fn right(self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub const fn inset(self, by: i32) -> Self {
        Rect::new(self.x + by, self.y + by, self.w - 2 * by, self.h - 2 * by)
    }

    pub const fn holds(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    #[cfg(test)]
    pub const fn meets(self, other: Rect) -> bool {
        self.x < other.right() && other.x < self.right() && self.y < other.bottom() && other.y < self.bottom()
    }
}

/// How a text is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Font {
    pub size: i32,
    pub bold: bool,
}

/// What a text does with its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fit {
    /// One line that must fit, from the left, in the middle or to the right.
    Left,
    Centre,
    Right,
    /// One line; a long path loses its middle.
    Path,
    /// Lines from the top; what does not fit ends in "...".
    Wrap,
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `v` units at `dpi`, in pixels.
pub(super) fn px(v: i32, dpi: u32) -> i32 {
    (i64::from(v) * i64::from(dpi) / 96) as i32
}

/// GDI's colour (blue in the high byte).
pub(super) const fn bgr(colour: Colour) -> u32 {
    (colour & 0xFF) << 16 | colour & 0xFF00 | colour >> 16 & 0xFF
}

pub(super) unsafe fn font(font: Font, dpi: u32) -> gdi::HFONT {
    let weight = if font.bold { gdi::FW_SEMIBOLD } else { gdi::FW_NORMAL };
    // SAFETY: plain values and a terminated name.
    unsafe { gdi::CreateFontW(-px(font.size, dpi), 0, 0, 0, weight as i32, 0, 0, 0, 1, 0, 0, gdi::CLEARTYPE_QUALITY as u32, 0, wide("Segoe UI").as_ptr()) }
}

pub(super) struct Canvas {
    dc: gdi::HDC,
    bitmap: gdi::HBITMAP,
    first: gdi::HGDIOBJ,
    bits: *mut u32,
    size: (i32, i32),
    dpi: u32,
    fonts: HashMap<Font, gdi::HFONT>,
    clip: RECT,
    /// Nothing outside it is drawn: the rest of the picture stays.
    limit: Option<RECT>,
}

impl Canvas {
    /// A picture of `size` pixels at `dpi`. `None`: the host gave no bitmap.
    pub fn new(size: (i32, i32), dpi: u32) -> Option<Self> {
        // SAFETY: a memory context and a bitmap of its own; released in `drop`.
        unsafe {
            let dc = gdi::CreateCompatibleDC(std::ptr::null_mut());
            let mut info: gdi::BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<gdi::BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = size.0;
            info.bmiHeader.biHeight = -size.1;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = std::ptr::null_mut();
            let bitmap = gdi::CreateDIBSection(dc, &info, gdi::DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                gdi::DeleteDC(dc);
                return None;
            }
            let first = gdi::SelectObject(dc, bitmap);
            gdi::SetBkMode(dc, gdi::TRANSPARENT as _);
            let clip = RECT { left: 0, top: 0, right: size.0, bottom: size.1 };
            Some(Canvas { dc, bitmap, first, bits: bits.cast(), size, dpi, fonts: HashMap::new(), clip, limit: None })
        }
    }

    pub fn is_for(&self, size: (i32, i32), dpi: u32) -> bool {
        self.size == size && self.dpi == dpi
    }

    fn pixels(&self, r: Rect) -> RECT {
        let p = |v| px(v, self.dpi);
        RECT { left: p(r.x), top: p(r.y), right: p(r.right()), bottom: p(r.bottom()) }
    }

    /// Keeps the next drawings inside these pixels (`None`: the whole
    /// picture), whatever [`Canvas::clip`] asks: a frame of an animation
    /// draws again only what changed.
    pub fn limit(&mut self, to: Option<RECT>) {
        self.limit = to;
        self.clip(None);
    }

    /// Nothing of `area` can be drawn under the limit.
    pub fn outside(&self, area: Rect) -> bool {
        let r = self.pixels(area);
        self.limit.is_some_and(|l| r.right <= l.left || r.left >= l.right || r.bottom <= l.top || r.top >= l.bottom)
    }

    /// Draws only inside `area` from now on (`None`: everywhere).
    pub fn clip(&mut self, area: Option<Rect>) {
        self.clip = area.map_or(RECT { left: 0, top: 0, right: self.size.0, bottom: self.size.1 }, |r| self.pixels(r));
        if let Some(l) = self.limit {
            let c = self.clip;
            self.clip = RECT { left: c.left.max(l.left), top: c.top.max(l.top), right: c.right.min(l.right), bottom: c.bottom.min(l.bottom) };
        }
        let c = self.clip;
        // SAFETY: the canvas's own context; the region is copied by the select.
        unsafe {
            let region = gdi::CreateRectRgn(c.left, c.top, c.right, c.bottom);
            gdi::SelectClipRgn(self.dc, region);
            gdi::DeleteObject(region);
        }
    }

    /// A filled box with corners of `radius`.
    pub fn fill(&mut self, area: Rect, radius: i32, colour: Colour) {
        self.shape(area, radius, None, colour, 1.0);
    }

    /// A frame of `width` inside the box.
    pub fn frame(&mut self, area: Rect, radius: i32, width: i32, colour: Colour) {
        self.shape(area, radius, Some(width), colour, 1.0);
    }

    /// A filled box at part `alpha` of its colour: a shadow, a glow.
    pub fn shade(&mut self, area: Rect, radius: i32, colour: Colour, alpha: f32) {
        self.shape(area, radius, None, colour, alpha.clamp(0.0, 1.0));
    }

    fn shape(&mut self, area: Rect, radius: i32, frame: Option<i32>, colour: Colour, alpha: f32) {
        let r = self.pixels(area);
        let radius = (px(radius, self.dpi) as f32).min((r.right - r.left).min(r.bottom - r.top) as f32 / 2.0);
        let frame = frame.map(|w| px(w, self.dpi).max(1) as f32);
        let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
        let (hx, hy) = ((r.right - r.left) as f32 / 2.0 - radius, (r.bottom - r.top) as f32 / 2.0 - radius);
        let (left, right) = (r.left.max(self.clip.left).max(0), r.right.min(self.clip.right).min(self.size.0));
        let (top, bottom) = (r.top.max(self.clip.top).max(0), r.bottom.min(self.clip.bottom).min(self.size.1));
        if left >= right || top >= bottom {
            return;
        }
        // The rows between the corners of a whole fill are all colour: no
        // sum per pixel there, which is most of a large window.
        let plain = frame.is_none() && alpha >= 1.0;
        let reach = radius.ceil() as i32;
        // SAFETY: GDI has finished with the bitmap; the loops stay inside it.
        unsafe { gdi::GdiFlush() };
        for y in top..bottom {
            if plain && y >= r.top + reach && y < r.bottom - reach {
                // SAFETY: 0 <= left < right <= width and 0 <= y < height.
                unsafe { std::slice::from_raw_parts_mut(self.bits.add((y * self.size.0 + left) as usize), (right - left) as usize) }.fill(colour);
                continue;
            }
            for x in left..right {
                // The distance to the box's edge, below zero inside.
                let (dx, dy) = (((x as f32 + 0.5 - cx).abs() - hx), ((y as f32 + 0.5 - cy).abs() - hy));
                let away = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                let mut cover = (0.5 - away).clamp(0.0, 1.0);
                if let Some(width) = frame {
                    cover -= (0.5 - (away + width)).clamp(0.0, 1.0);
                }
                cover *= alpha;
                if cover <= 0.0 {
                    continue;
                }
                // SAFETY: 0 <= x < width and 0 <= y < height, by the bounds above.
                unsafe {
                    let at = self.bits.add((y * self.size.0 + x) as usize);
                    *at = if cover >= 1.0 { colour } else { mix(*at, colour, cover) };
                }
            }
        }
    }

    /// A stroke of `width` with round ends between two places, in units.
    pub fn line(&mut self, from: (f32, f32), to: (f32, f32), width: f32, colour: Colour) {
        let k = self.dpi as f32 / 96.0;
        let (ax, ay, bx, by) = (from.0 * k, from.1 * k, to.0 * k, to.1 * k);
        let half = (width * k).max(1.0) / 2.0;
        let reach = half.ceil() as i32 + 1;
        let (left, right) = ((ax.min(bx) as i32 - reach).max(self.clip.left).max(0), (ax.max(bx) as i32 + reach).min(self.clip.right).min(self.size.0));
        let (top, bottom) = ((ay.min(by) as i32 - reach).max(self.clip.top).max(0), (ay.max(by) as i32 + reach).min(self.clip.bottom).min(self.size.1));
        let (vx, vy) = (bx - ax, by - ay);
        let len2 = (vx * vx + vy * vy).max(f32::EPSILON);
        // SAFETY: GDI has finished with the bitmap; the loops stay inside it.
        unsafe { gdi::GdiFlush() };
        for y in top..bottom {
            for x in left..right {
                let (px, py) = (x as f32 + 0.5 - ax, y as f32 + 0.5 - ay);
                let along = ((px * vx + py * vy) / len2).clamp(0.0, 1.0);
                let cover = (0.5 - ((px - along * vx).hypot(py - along * vy) - half)).clamp(0.0, 1.0);
                if cover > 0.0 {
                    // SAFETY: 0 <= x < width and 0 <= y < height, by the bounds above.
                    unsafe {
                        let at = self.bits.add((y * self.size.0 + x) as usize);
                        *at = mix(*at, colour, cover);
                    }
                }
            }
        }
    }

    /// The picture's pixels, row after row: what a fade starts from.
    pub fn pixels_now(&self) -> Vec<u32> {
        // SAFETY: GDI has finished, then the bitmap's own size.
        unsafe {
            gdi::GdiFlush();
            std::slice::from_raw_parts(self.bits, (self.size.0 * self.size.1) as usize).to_vec()
        }
    }

    /// Lays `old` over the picture at `keep` parts of 256: a step of a fade
    /// from the last picture to this one. An old picture of another size is
    /// left out.
    pub fn blend(&mut self, old: &[u32], keep: u32) {
        let count = (self.size.0 * self.size.1) as usize;
        if old.len() != count || keep == 0 {
            return;
        }
        let keep = keep.min(256);
        // SAFETY: GDI has finished, then the bitmap's own size.
        let now = unsafe {
            gdi::GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, count)
        };
        for (new, &old) in now.iter_mut().zip(old) {
            if *new != old {
                // Red and blue in one product, green in another.
                let part = |mask: u32| (((old & mask) * keep + (*new & mask) * (256 - keep)) >> 8) & mask;
                *new = part(0x00FF_00FF) | part(0x0000_FF00);
            }
        }
    }

    /// A ring of `width` inside the box, whole at `head` (degrees clockwise
    /// from the top), with a round end there, and fading out behind it.
    pub fn arc(&mut self, area: Rect, width: i32, head: i32, colour: Colour) {
        /// The part of the ring that shows.
        const TAIL: f32 = 0.8 * TAU;
        let r = self.pixels(area);
        let half = px(width, self.dpi).max(1) as f32 / 2.0;
        let (cx, cy) = ((r.left + r.right) as f32 / 2.0, (r.top + r.bottom) as f32 / 2.0);
        let middle = (r.right - r.left).min(r.bottom - r.top) as f32 / 2.0 - half;
        let head = (head as f32).to_radians();
        let (hx, hy) = (cx + middle * head.sin(), cy - middle * head.cos());
        let (left, right) = (r.left.max(self.clip.left).max(0), r.right.min(self.clip.right).min(self.size.0));
        let (top, bottom) = (r.top.max(self.clip.top).max(0), r.bottom.min(self.clip.bottom).min(self.size.1));
        // SAFETY: GDI has finished with the bitmap; the loops stay inside it.
        unsafe { gdi::GdiFlush() };
        for y in top..bottom {
            for x in left..right {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = (px - cx, py - cy);
                let ring = (0.5 - ((dx.hypot(dy) - middle).abs() - half)).clamp(0.0, 1.0);
                let behind = (head - dx.atan2(-dy)).rem_euclid(TAU);
                let end = (0.5 - ((px - hx).hypot(py - hy) - half)).clamp(0.0, 1.0);
                let cover = (ring * (1.0 - behind / TAIL).max(0.0)).max(end);
                if cover <= 0.0 {
                    continue;
                }
                // SAFETY: 0 <= x < width and 0 <= y < height, by the bounds above.
                unsafe {
                    let at = self.bits.add((y * self.size.0 + x) as usize);
                    *at = mix(*at, colour, cover);
                }
            }
        }
    }

    fn select(&mut self, set: Font) {
        let dpi = self.dpi;
        // SAFETY: the font lives as long as the canvas.
        unsafe {
            let handle = *self.fonts.entry(set).or_insert_with(|| font(set, dpi));
            gdi::SelectObject(self.dc, handle);
        }
    }

    pub fn text(&mut self, area: Rect, text: &str, set: Font, fit: Fit, colour: Colour) {
        self.select(set);
        let mut r = self.pixels(area);
        let line = gdi::DT_SINGLELINE | gdi::DT_VCENTER;
        let flags = match fit {
            Fit::Left => line | gdi::DT_END_ELLIPSIS,
            Fit::Centre => line | gdi::DT_CENTER | gdi::DT_END_ELLIPSIS,
            Fit::Right => line | gdi::DT_RIGHT | gdi::DT_END_ELLIPSIS,
            Fit::Path => line | gdi::DT_PATH_ELLIPSIS,
            Fit::Wrap => gdi::DT_WORDBREAK | gdi::DT_EDITCONTROL | gdi::DT_END_ELLIPSIS,
        };
        let text = wide(text);
        // SAFETY: the canvas's own context, a terminated text, no DT_MODIFYSTRING.
        unsafe {
            gdi::SetTextColor(self.dc, bgr(colour));
            gdi::DrawTextW(self.dc, text.as_ptr(), -1, &mut r, flags | gdi::DT_NOPREFIX);
        }
    }

    /// The pixels `text` takes, wrapped at `width` units when one is given.
    #[cfg(test)]
    pub fn measure(&mut self, text: &str, set: Font, width: Option<i32>) -> (i32, i32) {
        self.select(set);
        let mut r = RECT { left: 0, top: 0, right: width.map_or(0, |w| px(w, self.dpi)), bottom: 0 };
        let flags = if width.is_some() { gdi::DT_WORDBREAK | gdi::DT_EDITCONTROL } else { gdi::DT_SINGLELINE };
        let text = wide(text);
        // SAFETY: only measures.
        unsafe { gdi::DrawTextW(self.dc, text.as_ptr(), -1, &mut r, flags | gdi::DT_NOPREFIX | gdi::DT_CALCRECT) };
        (r.right, r.bottom)
    }

    pub fn icon(&mut self, area: Rect, icon: HICON) {
        let r = self.pixels(area);
        // SAFETY: the canvas's own context and the caller's icon.
        unsafe { DrawIconEx(self.dc, r.left, r.top, icon, r.right - r.left, r.bottom - r.top, 0, std::ptr::null_mut(), DI_NORMAL) };
    }

    /// Copies the picture to a window's context.
    pub fn show(&self, to: gdi::HDC) {
        // SAFETY: both contexts are alive.
        unsafe { gdi::BitBlt(to, 0, 0, self.size.0, self.size.1, self.dc, 0, 0, gdi::SRCCOPY) };
    }
}

fn mix(below: u32, over: Colour, cover: f32) -> u32 {
    let part = |shift: u32| {
        let (a, b) = ((below >> shift & 0xFF) as f32, (over >> shift & 0xFF) as f32);
        ((a + (b - a) * cover).round() as u32) << shift
    };
    part(16) | part(8) | part(0)
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: releases what `new` and `select` made, unselected first.
        unsafe {
            gdi::SelectObject(self.dc, self.first);
            gdi::SelectObject(self.dc, gdi::GetStockObject(gdi::SYSTEM_FONT));
            for font in self.fonts.values() {
                gdi::DeleteObject(*font);
            }
            gdi::DeleteObject(self.bitmap);
            gdi::DeleteDC(self.dc);
        }
    }
}
