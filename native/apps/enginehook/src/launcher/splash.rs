//! The desktop Play splash uses the same software canvas, embedded type and
//! palette as the in-game wait panel. No device is needed to paint it.
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use enginehook_d3d12::overlay::panel::canvas::{Area, Canvas, Face, Ink};
use enginehook_d3d12::overlay::panel::draw::{RULE, TEXT, TITLE, accent, ground};
use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi as gdi, UI::WindowsAndMessaging as wm};

use crate::progress::Stage;

pub(crate) const DRIVER: &str = "Loading graphics driver";

// The 624-unit OSD at the proportions of its three-line wait panel.
// Centre the one relevant line and meter in the space left by the footer.
pub(super) const WIDTH: i32 = 624;
pub(super) const HEIGHT: i32 = 105;
pub(super) const STYLE: u32 = wm::WS_POPUP;
pub(super) const EXTENDED: u32 = wm::WS_EX_NOACTIVATE | wm::WS_EX_TOOLWINDOW;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    label: &'static str,
    group: &'static str,
    index: usize,
    count: usize,
    done: u64,
    total: u64,
}

impl Frame {
    fn waiting(label: &'static str) -> Self {
        Self {
            label,
            group: "",
            index: 0,
            count: 0,
            done: 0,
            total: 0,
        }
    }

    fn stage(stage: Stage) -> Self {
        let label = match stage.id {
            "check" => "Checking game archives",
            "pieces" => "Preparing game archives",
            "textures" => "Preparing textures",
            "shaders" => "Preparing shaders",
            "pipelines" => "Preparing pipelines",
            "compact" => "Reclaiming disk space",
            _ => "Loading game",
        };
        Self {
            group: stage.group,
            ..Self::waiting(label)
        }
    }

    fn words(self) -> (String, String) {
        let mut title = self.label.to_owned();
        if self.count > 1 && self.index < self.count && !self.group.is_empty() {
            title.push_str(&format!(
                "   /   {} {} of {}",
                self.group,
                self.index + 1,
                self.count
            ));
        }
        let value = if self.total == 0 {
            String::new()
        } else {
            format!("{} / {}", self.done.min(self.total), self.total)
        };
        (title, value)
    }

    // One meter per group. Neither the device open nor discovery has a
    // denominator. Don't make the elapsed time look like a completion rate.
    fn meter(self, time: Option<f32>) -> (f32, f32) {
        if self.total != 0 {
            return (0.0, self.done.min(self.total) as f32 / self.total as f32);
        }
        let offset = time.map_or(0.5, |t| 0.5 - 0.5 * (t * 3.0).cos());
        (offset * 0.8, 0.2)
    }
}

// Publish counts together. A late draw must never put the previous pass's
// denominator beside a new title. No drawing or GDI runs under this lock.
#[derive(Clone)]
pub(crate) struct Feed(Arc<Mutex<Frame>>);

impl Feed {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Frame::waiting(
            "Checking graphics cache",
        ))))
    }

    pub(crate) fn waiting(&self, label: &'static str) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Frame::waiting(label);
    }

    pub(crate) fn stage(&self, stage: Stage) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Frame::stage(stage);
    }

    pub(crate) fn progress(&self, index: usize, count: usize, done: u64, total: u64) {
        let mut frame = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (frame.index, frame.count, frame.done, frame.total) = (index, count, done, total);
    }

    fn read(&self) -> Frame {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) struct Panel {
    feed: Feed,
    canvas: Canvas,
    ink: Ink,
    last: Option<Frame>,
    start: Instant,
    motion: bool,
}

impl Panel {
    pub(super) fn new(feed: Feed) -> Result<Self, &'static str> {
        Ok(Self {
            feed,
            canvas: Canvas::default(),
            ink: Ink::new()?,
            last: None,
            start: Instant::now(),
            motion: super::window::animations(),
        })
    }

    pub(super) fn changed(&self) -> bool {
        let frame = self.feed.read();
        self.last != Some(frame) || self.motion && frame.total == 0
    }

    fn draw(&mut self, width: usize, height: usize) {
        let frame = self.feed.read();
        self.last = Some(frame);
        let k = width as f32 / WIDTH as f32;
        let w = width as f32;
        let inset = (12.0 * k).round();
        let baseline = 52.0 * k;
        let track = Area {
            x: inset,
            y: (60.0 * k).round(),
            w: w - inset * 2.0,
            h: (4.0 * k).round().max(1.0),
        };
        let canvas = &mut self.canvas;
        canvas.start(width, height);
        canvas.fill(
            Area {
                x: 0.0,
                y: 0.0,
                w,
                h: height as f32,
            },
            0.0,
            ground(),
        );
        canvas.fill(track, 0.0, RULE);
        let (offset, fill) = frame.meter(self.motion.then(|| self.start.elapsed().as_secs_f32()));
        if fill > 0.0 {
            canvas.fill(
                Area {
                    x: inset + offset * track.w,
                    w: fill * track.w,
                    ..track
                },
                0.0,
                accent(),
            );
        }
        let (title, value) = frame.words();
        let mut face = Face {
            px: (TITLE.0 * 1.2 * k).round().max(1.0) as u16,
            strong: false,
            display: true,
        };
        let ink = &mut self.ink;
        while face.px > 1 && ink.width(face, &title) + ink.width(face, &value) + inset > track.w {
            face.px -= 1;
        }
        let right = w - inset - ink.width(face, &value);
        canvas.text(ink, face, inset, baseline, &title, TEXT);
        canvas.text(ink, face, right, baseline, &value, accent());
        // The OSD writes RGBA. A top-down 32-bit BI_RGB bitmap needs BGRA.
        for pixel in &mut canvas.pixels {
            *pixel = pixel.swap_bytes().rotate_right(8);
        }
    }

    pub(super) fn paint(&mut self, hwnd: HWND) {
        // SAFETY: WM_PAINT on the owning thread. The opaque image is exactly
        // width * height u32s, in scanline order, and lives through the blit.
        unsafe {
            let mut ps = std::mem::zeroed();
            let dc = gdi::BeginPaint(hwnd, &mut ps);
            let mut rect = std::mem::zeroed();
            wm::GetClientRect(hwnd, &mut rect);
            let (w, h) = (rect.right, rect.bottom);
            if !dc.is_null() && w > 0 && h > 0 {
                self.draw(w as usize, h as usize);
                let mut info: gdi::BITMAPINFO = std::mem::zeroed();
                let header = &mut info.bmiHeader;
                header.biSize = size_of::<gdi::BITMAPINFOHEADER>() as u32;
                header.biWidth = w;
                header.biHeight = -h;
                header.biPlanes = 1;
                header.biBitCount = 32;
                header.biCompression = gdi::BI_RGB;
                gdi::SetDIBitsToDevice(
                    dc,
                    0,
                    0,
                    w as u32,
                    h as u32,
                    0,
                    0,
                    0,
                    h as u32,
                    self.canvas.pixels.as_ptr().cast(),
                    &info,
                    gdi::DIB_RGB_COLORS,
                );
            }
            gdi::EndPaint(hwnd, &ps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::{CHECK, COMPACT, PIECES, PIPELINES, SHADERS, TEXTURES};

    #[test]
    fn counts_reset_on_stage_changes_and_follow_the_current_pass() {
        let feed = Feed::new();
        assert!(feed.read().words().1.is_empty());
        for stage in [CHECK, PIECES, TEXTURES, COMPACT, SHADERS, PIPELINES] {
            feed.stage(stage);
            let start = feed.read();
            assert_ne!(start.label, "Loading game");
            assert_eq!(start.words().1, "");
            feed.progress(0, 1, 23, 100);
            assert_eq!(feed.read().meter(None), (0.0, 0.23));
            assert_eq!(feed.read().words().1, "23 / 100");
        }
        feed.stage(SHADERS);
        feed.progress(1, 3, 0, 200);
        assert_eq!(
            feed.read().words(),
            (
                "Preparing shaders   /   Pass 2 of 3".into(),
                "0 / 200".into()
            )
        );
        assert_eq!(feed.read().meter(None), (0.0, 0.0));
        feed.progress(2, 3, 221, 220);
        assert_eq!(feed.read().meter(None), (0.0, 1.0));
        assert_eq!(feed.read().words().1, "220 / 220");
        feed.waiting("Starting game");
        assert_eq!(feed.read().words(), ("Starting game".into(), String::new()));
    }

    #[test]
    fn unknown_work_never_invents_a_percentage_and_respects_reduced_motion() {
        let feed = Feed::new();
        feed.waiting(DRIVER);
        let frame = feed.read();
        assert_eq!(frame.words().1, "");
        assert_ne!(frame.meter(Some(0.0)), frame.meter(Some(0.8)));
        let mut panel = Panel::new(feed.clone()).unwrap();
        panel.motion = false;
        panel.draw(624, 105);
        assert!(!panel.changed());
        panel.motion = true;
        assert!(panel.changed());
        feed.stage(PIPELINES);
        feed.progress(0, 1, 123, 456);
        panel.draw(624, 105);
        assert!(!panel.changed());
        feed.progress(0, 1, 124, 456);
        assert!(panel.changed());
    }

    #[test]
    fn the_desktop_bitmap_uses_the_osd_palette_and_meter_at_each_scale() {
        let feed = Feed::new();
        feed.stage(PIPELINES);
        feed.progress(0, 1, 1, 2);
        let mut panel = Panel::new(feed).unwrap();
        for (w, h) in [(624, 105), (936, 158), (1248, 210)] {
            panel.draw(w, h);
            let pixels = &panel.canvas.pixels;
            assert_eq!(pixels.len(), w * h);
            assert_eq!(pixels[0], 0xff000000 | ground().0);
            let row = (62 * w / 624) * w;
            assert_eq!(pixels[row + w / 2 - 1], 0xff000000 | accent().0);
            assert_ne!(pixels[row + w / 2], pixels[row + w / 2 - 1]);
            assert_ne!(pixels[row + w / 2], pixels[0]);
        }
    }

    #[test]
    #[ignore = "exports the offscreen panel to the temporary directory"]
    fn render_splash_preview() {
        let feed = Feed::new();
        feed.waiting(DRIVER);
        let mut panel = Panel::new(feed).unwrap();
        panel.motion = false;
        panel.draw(998, 168);
        let pixels: Vec<u8> = panel
            .canvas
            .pixels
            .iter()
            .flat_map(|pixel| pixel.to_le_bytes())
            .collect();
        std::fs::write(
            std::env::temp_dir().join("vint-startup-preview.bgra"),
            pixels,
        )
        .unwrap();
    }
}
