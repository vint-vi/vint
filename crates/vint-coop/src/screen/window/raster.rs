//! Co-op's own windows use the same embedded text, grid and default
//! colours as VINT's in-game panels, plus transparent player name tags.

use vint_abi::panel::{Band, Panel, Span, Tone};
use vint_osd::{ACCENT, CELL_W, Grid, INK, Text, mocha};

/// Rows' heights before scaling.
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
}

impl Look {
    /// The corner panel's: closer set, with no line around it.
    pub(crate) fn corner(scale: f32) -> Look {
        Look {
            scale,
            margin: 12,
            row: 22,
            border: false,
        }
    }

    /// The name tag's in co-op's own windows: its text close to its window's edges, room
    /// for the stroke.
    pub(crate) fn scale(&self) -> f32 {
        self.scale
    }

    pub(crate) fn bare(scale: f32) -> Look {
        Look {
            scale,
            margin: 3,
            row: 22,
            border: false,
        }
    }

    /// A length before scaling, in the picture's pixels.
    pub(crate) fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

/// Between a corner's panel and the window's edges, before scaling.
pub(crate) const CORNER_INSET: u32 = 16;

/// The scale co-op's panels are drawn at for a window of `dpi`: the monitor's scale for
/// text (its DPI over 96) times 3/4, in eighths, as vint's overlay draws them when the
/// picture is not stretched.
pub(crate) fn corner_scale(dpi: u32) -> f32 {
    const AT_96_DPI: f32 = 0.75;
    ((dpi.max(1) as f32 / 96.0 * AT_96_DPI * 8.0).round() / 8.0).clamp(0.5, 4.0)
}

const RULE: [u8; 3] = mocha::RULE;
const MARK: [u8; 3] = ACCENT;
const CANVAS: [u8; 3] = mocha::DEEP;

const BACKGROUND: [u8; 3] = INK;
const BORDER: [u8; 3] = mocha::RULE;
const TITLE_BAND: [u8; 3] = mocha::DEEP;
const SELECTED_BAND: [u8; 3] = mocha::SELECTED;

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => ACCENT,
        Tone::Value => mocha::VALUE,
        Tone::Now => mocha::NOW,
        Tone::Text => mocha::PAPER,
        Tone::Dim => mocha::DIM,
        Tone::Fixed => mocha::FIXED,
        Tone::Later => mocha::LATER,
        Tone::Rgb(colour) => mocha::label(colour),
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Canvas { tall, .. } => u32::from(*tall),
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) {
        1
    } else {
        look.margin
    }
}

/// The panel's size in pixels before scaling.
pub(crate) fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look)
        + look.margin
        + panel
            .rows
            .iter()
            .map(|r| row_height(&r.band, look))
            .sum::<u32>();
    (width, height)
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
}

fn text_grid(panel: &Panel, look: Look, width: u32, height: u32) -> Grid {
    Grid {
        width,
        height,
        columns: panel.columns,
        margin: look.margin,
        scale: look.scale,
        // Co-op's own panels allocate one cell per character.
        char_width: |_| 1,
        traditional_cjk: false,
        centred: false,
    }
}

fn text(span: &Span) -> Text<'_> {
    Text {
        column: span.column,
        text: &span.text,
        colour: tone(span.tone),
        bold: matches!(span.tone, Tone::Heading | Tone::Value),
    }
}

/// Draw bands before blending the scaled Kumbh Sans glyphs over them.
pub(crate) fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![BACKGROUND; (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, BORDER);
        fill(0, height - one, width, height, BORDER);
        fill(0, 0, one, height, BORDER);
        fill(width - one, 0, width, height, BORDER);
    }
    let mut y = top(panel, &look);
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, TITLE_BAND),
            Band::Selected => fill(
                px(look.margin / 2),
                y0,
                width - px(look.margin / 2),
                y1,
                SELECTED_BAND,
            ),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(
                    px(look.margin),
                    line,
                    width - px(look.margin),
                    line + one,
                    RULE,
                );
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, RULE);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, RULE);
                let along =
                    |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    let shade = mocha::meter(colour, parts.len() == 1 && mark.is_none());
                    fill(along(at), top, along(next), bottom, shade);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
            }
            Band::Canvas { dots, .. } => {
                let (left, right) = (look.margin, w - look.margin);
                fill(px(left), y0, px(right), y1, CANVAS);
                for dot in dots {
                    let side = u32::from(dot.size.max(1));
                    let x = left + u32::from(dot.x);
                    let top = y + u32::from(dot.y);
                    let (x0, t0) = (
                        x.saturating_sub(side / 2).max(left),
                        top.saturating_sub(side / 2).max(y),
                    );
                    let (x1, t1) = ((x0 + side).min(right), (t0 + side).min(y + rh));
                    if x0 < x1 && t0 < t1 {
                        fill(px(x0), px(t0), px(x1), px(t1), mocha::label(dot.colour));
                    }
                }
            }
            Band::Plain | Band::Head => {}
        }
        y += rh;
    }
    let grid = text_grid(panel, look, width, height);
    let mut y = top(panel, &look);
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        if !row.spans.is_empty()
            && matches!(
                row.band,
                Band::Plain | Band::Title | Band::Selected | Band::Head
            )
        {
            grid.rgb(
                &mut pixels,
                y..y + rh,
                row.band == Band::Head,
                row.spans.iter().map(text),
            );
        }
        y += rh;
    }
    Picture {
        width,
        height,
        pixels,
    }
}

/// The colour of a text's stroke, and how opaque it is at most.
const STROKE: [u8; 3] = [0; 3];
const STROKE_ALPHA: f32 = 0.75;

/// A one-row panel's text alone over nothing, with a thin dark stroke around it: the name
/// tag in co-op's own windows, which can be see-through. Premultiplied BGRA, top to bottom.
pub(crate) fn raster_bare(panel: &Panel, look: Look) -> (u32, u32, Vec<[u8; 4]>) {
    let (w, h) = size(panel, &look);
    let (width, height) = (look.px(w).max(1), look.px(h).max(1));
    let mut cover = vec![0f32; (width * height) as usize];
    let mut colour = vec![[0u8; 3]; cover.len()];
    let grid = Grid {
        centred: true,
        ..text_grid(panel, look, width, height)
    };
    let mut y = top(panel, &look);
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        if matches!(row.band, Band::Plain | Band::Selected | Band::Title) {
            grid.paint(
                y..y + rh,
                false,
                row.spans.iter().map(text),
                |at, c, alpha| {
                    let k = f32::from(alpha) / 255.0;
                    if k > cover[at] {
                        cover[at] = k;
                        colour[at] = c;
                    }
                },
            );
        }
        y += rh;
    }
    // The stroke: the text's cover spread a pixel (more on a large scale) each way.
    let r = (look.scale.round() as i32).max(1);
    let mut stroke = vec![0f32; cover.len()];
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let mut most = 0f32;
            for dy in -r..=r {
                for dx in -r..=r {
                    let (sx, sy) = (x + dx, y + dy);
                    if sx >= 0 && sy >= 0 && sx < width as i32 && sy < height as i32 {
                        most = most.max(cover[(sy as u32 * width + sx as u32) as usize]);
                    }
                }
            }
            stroke[(y as u32 * width + x as u32) as usize] = most * STROKE_ALPHA;
        }
    }
    let pixels = cover
        .iter()
        .zip(&stroke)
        .zip(&colour)
        .map(|((&c, &s), rgb)| {
            let under = s * (1.0 - c);
            let alpha = c + under;
            let ch = |n: usize| {
                (f32::from(rgb[n]) * c + f32::from(STROKE[n]) * under)
                    .round()
                    .min(255.0) as u8
            };
            [
                ch(2),
                ch(1),
                ch(0),
                (alpha * 255.0).round().min(255.0) as u8,
            ]
        })
        .collect();
    (width, height, pixels)
}

/// The left of a panel `w` wide whose resting left is `rest`, slid `off` of the way (0
/// to 1) from there to the right edge of an output `width` wide, and how much of it is
/// on the screen; `None` when none of it is.
pub(crate) fn slid(rest: u32, w: u32, width: u32, off: f32) -> Option<(u32, u32)> {
    let travel = width.saturating_sub(rest) as f32;
    let x = rest + (travel * off.clamp(0.0, 1.0)).round() as u32;
    let visible = w.min(width.saturating_sub(x));
    (visible > 0).then_some((x, visible))
}

/// The top left of a name tag `w` x `h` pixels whose bottom centre is at
/// (`x`, `y`), fractions of an output `width` x `height` from its top
/// left, kept inside the output (at its left and top if it is larger).
/// A position that is not a number is the middle of the output.
pub(crate) fn tag_origin(x: f32, y: f32, w: u32, h: u32, width: u32, height: u32) -> (u32, u32) {
    let at = |fraction: f32, whole: u32, size: u32, centred: bool| {
        let fraction = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let edge = fraction * whole as f32
            - if centred {
                size as f32 / 2.0
            } else {
                size as f32
            };
        (edge.round().max(0.0) as u32).min(whole.saturating_sub(size))
    };
    (at(x, width, w, true), at(y, height, h, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vint_abi::panel::{Row, Span};

    fn one_line(text: &str) -> Panel {
        Panel {
            columns: text.len() as u16,
            rows: vec![Row {
                band: Band::Plain,
                spans: vec![Span {
                    column: 0,
                    text: text.into(),
                    tone: Tone::Heading,
                }],
            }],
        }
    }

    #[test]
    fn the_tag_stands_on_its_position() {
        assert_eq!(tag_origin(0.5, 0.5, 100, 20, 1000, 500), (450, 230));
    }

    #[test]
    fn the_tag_stays_on_the_screen() {
        assert_eq!(tag_origin(0.0, 0.0, 100, 20, 1000, 500), (0, 0));
        assert_eq!(tag_origin(1.0, 1.0, 100, 20, 1000, 500), (900, 480));
        assert_eq!(
            tag_origin(f32::NAN, f32::INFINITY, 100, 20, 1000, 500),
            (450, 230)
        );
        assert_eq!(tag_origin(0.5, 0.5, 2000, 900, 1000, 500), (0, 0));
    }

    #[test]
    fn a_sliding_panel_is_cut_at_the_edge() {
        assert_eq!(slid(780, 200, 1000, 0.0), Some((780, 200)));
        assert_eq!(slid(780, 200, 1000, 0.5), Some((890, 110)));
        assert_eq!(slid(780, 200, 1000, 1.0), None);
    }

    #[test]
    fn the_scale_follows_the_monitor_in_eighths() {
        assert_eq!(corner_scale(96), 0.75);
        assert_eq!(corner_scale(144), 1.125);
        assert_eq!(corner_scale(120), 1.0);
        assert_eq!(corner_scale(0), 0.5);
    }

    #[test]
    fn a_picture_is_the_panel_size_times_the_scale_and_has_its_text() {
        let look = Look::corner(1.0);
        let panel = one_line("Kite  12 m");
        let (w, h) = size(&panel, &look);
        assert_eq!((w, h), (2 * 12 + 10 * CELL_W, 2 * 12 + 22));
        let picture = raster(&panel, look);
        assert_eq!((picture.width, picture.height), (w, h));
        assert!(
            picture.pixels.iter().any(|&p| p == tone(Tone::Heading)),
            "the text is drawn in its tone"
        );
        assert!(picture.pixels.iter().any(|&p| p == BACKGROUND));
    }

    #[test]
    fn a_narrow_name_is_centred_above_the_player() {
        let (w, _, pixels) = raster_bare(&one_line("iiiiiiii"), Look::bare(1.0));
        let columns = pixels
            .iter()
            .enumerate()
            .filter(|(_, rgba)| rgba[3] > 0)
            .map(|(i, _)| i as u32 % w);
        let left = columns.clone().min().unwrap();
        let right = w - 1 - columns.max().unwrap();
        assert!(
            left.abs_diff(right) <= 2,
            "side bearings {left} and {right}"
        );
    }

    #[test]
    fn a_bare_tag_is_clear_but_for_its_text_and_stroke() {
        let look = Look::bare(1.0);
        let (w, h, pixels) = raster_bare(&one_line("Kite"), look);
        assert_eq!(pixels.len(), (w * h) as usize);
        assert_eq!(pixels[0], [0, 0, 0, 0], "the corner is see-through");
        let white = tone(Tone::Heading);
        assert!(
            pixels
                .iter()
                .any(|p| p[3] == 255 && [p[2], p[1], p[0]] == white),
            "the text is solid"
        );
        assert!(
            pixels.iter().any(|p| p[3] > 0 && p[3] < 255 && p[0] < 20),
            "a dark stroke around it"
        );
        // Premultiplied: no channel above its alpha.
        assert!(
            pixels
                .iter()
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
        );
    }
}
