//! Settings coordinates are authored at 2560 × 1440. The backdrop is original
//! artwork shared with the launcher. Only rebuild it on an output size change.
use super::*;
use windows::Win32::{Graphics::Imaging::*, System::Com::*, UI::Shell::SHCreateMemStream};

fn backdrop(width: u32, height: u32) -> windows::core::Result<Vec<[u8; 3]>> {
    // SAFETY: decode only our embedded resource. The stream, frame and
    // converter live through CopyPixels. Balance only our own COM init.
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = (|| {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = SHCreateMemStream(Some(include_bytes!("../../../../assets/dusk.png")))
                .ok_or_else(windows::core::Error::from_thread)?;
            let decoder = factory.CreateDecoderFromStream(
                &stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnLoad,
            )?;
            let frame = decoder.GetFrame(0)?;
            let scale = factory.CreateBitmapScaler()?;
            scale.Initialize(&frame, width, height, WICBitmapInterpolationModeLinear)?;
            let rgb = WICConvertBitmapSource(&GUID_WICPixelFormat24bppRGB, &scale)?;
            let mut pixels = vec![[0u8; 3]; width as usize * height as usize];
            rgb.CopyPixels(std::ptr::null(), width * 3, pixels.as_flattened_mut())?;
            // Keep help readable across the bright edge.
            for pixel in &mut pixels {
                *pixel = mix(*pixel, INK, 0.25);
            }
            Ok(pixels)
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        result
    }
}

struct Canvas {
    grid: Grid,
    pixels: Vec<[u8; 3]>,
    scale: f32,
    left: u32,
    top: u32,
}

impl Canvas {
    fn bounds(&self, rect: [u32; 4]) -> [u32; 4] {
        let [x, y, r, b] = rect.map(|v| (v as f32 * self.scale).round() as u32);
        [
            self.left + x,
            self.top + y,
            (self.left + r).min(self.grid.width),
            (self.top + b).min(self.grid.height),
        ]
    }

    fn label(
        &mut self,
        rect: [u32; 4],
        text: &str,
        size: f32,
        align: f32,
        ink: [u8; 3],
        display: bool,
    ) {
        let bounds = self.bounds(rect);
        let pixels = &mut self.pixels;
        self.grid
            .label(text, bounds, size * self.scale * 0.85, align, display, |at, a| {
                pixels[at] = mix(pixels[at], ink, a as f32 / 255.);
            });
    }

    fn band(&mut self, rect: [u32; 4], tab: bool, selected: bool) {
        let [x, y, r, b] = self.bounds(rect);
        let stride = self.grid.width;
        for j in y..b {
            let slant = if tab { (b - j) / 8 } else { 0 };
            let end = (r + slant).min(stride);
            for i in (x + slant)..end {
                let px = &mut self.pixels[(j * stride + i) as usize];
                let f = (i - x) as f32 / (r - x) as f32;
                if selected {
                    let tail =
                        ((f - 0.77) * 4.5 + (j - y) as f32 / (b - y) as f32 * 0.13).clamp(0., 1.);
                    *px = mix([255; 3], [232, 190, 237], tail);
                } else if tab {
                    let edge = (j - y).min(b - j - 1).min(i - x - slant).min(end - i - 1);
                    *px = mix(
                        *px,
                        [255; 3],
                        if edge < (self.scale * 2.).ceil() as u32 {
                            0.48
                        } else {
                            0.09
                        },
                    );
                } else {
                    *px = mix(*px, [255; 3], (1. - f) * 0.4);
                }
            }
        }
    }
}

fn wrap(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty()
            && vint_core::i18n::display_width(&line) + 1 + vint_core::i18n::display_width(word)
                > limit
        {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        for c in word.chars() {
            if vint_core::i18n::display_width(&line) + vint_core::i18n::char_width(c) > limit {
                out.push(std::mem::take(&mut line));
            }
            line.push(c);
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

pub(super) fn full(panel: &Panel, page: usize, sony: bool, width: u32, height: u32) -> Picture {
    static BACK: Mutex<Option<Picture>> = Mutex::new(None);
    let pixels = {
        let mut back = BACK.lock().unwrap_or_else(|e| e.into_inner());
        if back
            .as_ref()
            .is_none_or(|b| (b.width, b.height) != (width, height))
        {
            let pixels =
                backdrop(width, height).unwrap_or_else(|_| vec![INK; (width * height) as usize]);
            *back = Some(Picture {
                width,
                height,
                pixels,
                coverage: vec![],
            });
        }
        back.as_ref().unwrap().pixels.clone()
    };
    let scale = (width as f32 / 2560.).min(height as f32 / 1440.);
    let mut c = Canvas {
        grid: text_grid(panel, Look::menu(1), width, height),
        pixels,
        scale,
        left: (width - (2560. * scale) as u32) / 2,
        top: (height - (1440. * scale) as u32) / 2,
    };
    let white = [255; 3];
    let title = &panel.rows[0].spans;
    c.label([43, 24, 1380, 91], &title[0].text, 51., 0., white, true);
    c.band([43, 111, 93, 146], true, true);
    c.label(
        [46, 111, 91, 146],
        if sony { "L1" } else { "LB" },
        24.,
        0.5,
        INK,
        false,
    );
    let mut x = 107;
    for (i, tab) in title[1..].iter().enumerate() {
        let name = tab.text.trim_matches([' ', '[', ']']);
        let w = (vint_core::i18n::display_width(name) as u32 * 18 + 60).clamp(110, 365);
        c.band([x, 102, x + w, 155], true, i == page);
        c.label(
            [x + 12, 102, x + w - 6, 155],
            name,
            36.,
            0.5,
            if i == page { INK } else { white },
            true,
        );
        x += w + 14;
    }
    c.band([x, 111, x + 50, 146], true, true);
    c.label(
        [x + 3, 111, x + 48, 146],
        if sony { "R1" } else { "RB" },
        24.,
        0.5,
        INK,
        false,
    );
    let about = &panel.rows[1].spans;
    let entries = &panel.rows[3..];
    let split = entries
        .iter()
        .position(|r| r.band == Band::Rule)
        .unwrap_or(entries.len());
    let focus = entries[..split].iter().find(|r| r.band == Band::Selected);
    let width = 1292;
    c.label([43, 240, width, 308], &about[0].text, 43., 0., white, true);
    if let Some(count) = about.get(1) {
        c.label(
            [43, 1260, 260, 1318],
            &count.text.replace('/', "  /  "),
            32.,
            0.,
            white,
            false,
        );
        if let Some((at, total)) = count.text.split_once('/')
            && let (Ok(at), Ok(total)) = (at.parse::<u32>(), total.parse::<u32>())
            && total > split as u32
            && let Some(pos) = entries[..split]
                .iter()
                .position(|r| r.band == Band::Selected)
        {
            let start = at.saturating_sub(pos as u32 + 1);
            let y = 317 + start * 910 / total;
            c.band([1305, y, 1314, y + 910 * split as u32 / total], false, true);
        }
    }
    let pitch = 91;
    for (i, row) in entries[..split].iter().enumerate() {
        if row.spans.is_empty() {
            continue;
        }
        let y = 317 + i as u32 * pitch;
        let selected = row.band == Band::Selected;
        if selected {
            c.band([43, y, width, y + pitch], false, true);
        } else {
            c.band([43, y + pitch - 2, width, y + pitch], false, false);
        }
        for (j, s) in row.spans.iter().enumerate() {
            let anchor = |column: u16| match column {
                0..=2 => 65,
                34 => 638,
                60 => 1055,
                n => 43 + u32::from(n) * 16,
            };
            let end = row
                .spans
                .get(j + 1)
                .map_or(width, |v| anchor(v.column))
                .saturating_sub(22);
            let ink = if selected {
                INK
            } else if s.tone == Tone::Fixed {
                [255, 250, 148]
            } else {
                white
            };
            c.label(
                [anchor(s.column), y, end, y + pitch],
                &s.text,
                if j == 0 { 33. } else { 30. },
                if j == 0 { 0. } else { 1. },
                ink,
                false,
            );
        }
    }
    if let Some(label) = focus.and_then(|r| r.spans.first()) {
        c.label([1574, 240, 2517, 308], &label.text, 48., 0., white, true);
    }
    c.band([1574, 314, 2517, 317], false, false);
    let mut y = 345;
    for row in entries
        .iter()
        .skip(split + 1)
        .take(entries.len().saturating_sub(split + 2))
    {
        for span in &row.spans {
            for line in wrap(&span.text, 49) {
                let ink = match span.tone {
                    Tone::Later | Tone::Fixed => [255, 250, 180],
                    Tone::Now => [255, 222, 255],
                    _ => white,
                };
                c.label([1574, y, 2517, y + 50], &line, 32., 0., ink, false);
                y += 50;
            }
            if !span.text.is_empty() {
                y += 16;
            }
        }
    }
    if let Some(hints) = entries.last().and_then(|r| r.spans.first()) {
        c.label([43, 1340, 2517, 1410], &hints.text, 37., 1., white, true);
    }
    Picture {
        width: c.grid.width,
        height: c.grid.height,
        pixels: c.pixels,
        coverage: Vec::new(),
    }
}

pub(super) fn small(panel: &Panel, look: Look, surface: Surface) -> Picture {
    let mut pic = raster_panel(panel, look, surface);
    if look.bare {
        pic.coverage = pic
            .pixels
            .iter()
            .map(|p| if *p == [0; 3] { 0 } else { 255 })
            .collect();
    } else if matches!(surface, Surface::Notice | Surface::Picture(true)) {
        let stripe = look.px(4).max(1).min(pic.width);
        for y in 0..pic.height {
            let first = (y * pic.width) as usize;
            let range = first..first + stripe as usize;
            pic.pixels[range.clone()].fill(accent());
            if !pic.coverage.is_empty() {
                pic.coverage[range].fill(255);
            }
        }
    }
    pic
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_and_backdrop_survive_resolution_and_layout_changes() {
        let span = |text: &str| Span {
            column: 0,
            text: text.into(),
            tone: Tone::Text,
        };
        let row = |band, spans| Row { band, spans };
        let panel = Panel {
            columns: 76,
            rows: vec![
                row(
                    Band::Title,
                    vec![span("Settings"), span("Picture"), span("Pad")],
                ),
                row(Band::Plain, vec![span("Picture"), span("1/25")]),
                row(Band::Rule, vec![]),
                row(Band::Selected, vec![span("Exposure (EV)")]),
                row(Band::Rule, vec![]),
                row(Band::Plain, vec![span("A/Enter")]),
            ],
        };
        for (width, height, sony) in [
            (1280, 720, false),
            (1920, 1080, true),
            (2560, 1440, false),
            (3440, 1440, true),
        ] {
            let pic = full(&panel, 0, sony, width, height);
            let unit = height as f32 / 1440.;
            let x = (width - (unit * 2560.) as u32) / 2 + (unit * 700.) as u32;
            assert_ne!(pic.pixels[0], INK, "embedded backdrop should decode");
            assert_eq!(
                pic.pixels[((unit * 360.) as u32 * width + x) as usize],
                [255; 3]
            );
            assert!(pic.coverage.is_empty());
        }
    }

    #[test]
    fn panel_backing_is_shared_but_bare_fps_is_clear() {
        let panel = Panel {
            columns: 20,
            rows: vec![Row {
                band: Band::Plain,
                spans: vec![Span {
                    column: 0,
                    text: "Settings".into(),
                    tone: Tone::Text,
                }],
            }],
        };
        for surface in [
            Surface::Panel,
            Surface::Notice,
            Surface::Picture(false),
            Surface::Hud(1),
            Surface::Hud(2),
        ] {
            let pic = small(&panel, Look::corner(1.), surface);
            assert_eq!(pic.pixels[10], palette().background);
            assert_eq!(
                pic.coverage.get(10).copied().unwrap_or(255),
                *composite::OPACITY
            );
        }
        let bare = small(
            &panel,
            Look {
                bare: true,
                ..Look::corner(1.)
            },
            Surface::Hud(3),
        );
        assert_eq!(bare.coverage[10], 0);
        assert!(bare.coverage.contains(&255));
    }
}
