//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`vint_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

pub mod perf;
pub(crate) mod threads;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use vint_osd::{ACCENT, CELL_W, Grid, INK, Text, mocha};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter {
        parts: Vec<(u16, [u8; 3])>,
        mark: Option<u16>,
        thick: u8,
    },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]) and the middle of its top ([`show_at_top`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
}

const PLACES: [Place; 3] = [Place::Middle, Place::Corner, Place::Top];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Panel)>>,
}

static SLOTS: [Slot; 3] = [const {
    Slot {
        shown: AtomicBool::new(false),
        panel: Mutex::new(None),
    }
}; 3];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) -> u64 {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    *slot.panel.lock().unwrap_or_else(|e| e.into_inner()) = Some((number, panel));
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
    number
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(
        SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)),
        Ordering::Release,
    );
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    put(Place::Middle, panel);
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    take_away(Place::Middle);
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows `panel` in the middle of the top from the next present on and returns
/// its panel number so the caller can later hide only this panel
/// ([`hide_top_if`]).
pub(crate) fn show_at_top_numbered(panel: Panel) -> u64 {
    put(Place::Top, panel)
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
}

/// Shows no panel at the top from the next present on, only if the panel
/// currently stored there is still the one numbered `number`.
pub(crate) fn hide_top_if(number: u64) {
    let slot = &SLOTS[Place::Top as usize];
    let panel = slot.panel.lock().unwrap_or_else(|e| e.into_inner());
    if panel.as_ref().is_some_and(|(n, _)| *n == number) {
        take_away(Place::Top);
    }
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
    /// No panel behind the text: drawn on black, and only the text's pixels are copied out (F3's fps-only mode).
    bare: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look {
            scale: scale as f32,
            margin: MARGIN,
            row: ROW_H,
            border: true,
            bare: false,
        }
    }

    /// The corner panel's: closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look {
            scale,
            margin: 12,
            row: 22,
            border: false,
            bare: false,
        }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

// VINT shares the launcher's Mocha accents and neutral canvas. Keep the original
// palettes when a launch explicitly requests them.
#[derive(Clone, Copy)]
struct Palette {
    background: [u8; 3],
    border: [u8; 3],
    title_band: [u8; 3],
    selected_band: [u8; 3],
    rule: [u8; 3],
    heading: [u8; 3],
    text: [u8; 3],
    dim: [u8; 3],
}

const MOCHA: Palette = Palette {
    background: INK,
    border: mocha::RULE,
    title_band: mocha::DEEP,
    selected_band: mocha::SELECTED,
    rule: mocha::RULE,
    heading: ACCENT,
    text: mocha::PAPER,
    dim: mocha::DIM,
};

const PURPLE: Palette = Palette {
    background: [38, 16, 64],
    border: [214, 51, 160],
    title_band: [70, 32, 110],
    selected_band: [150, 40, 125],
    rule: [104, 56, 150],
    heading: [255, 176, 84],
    text: [246, 238, 250],
    dim: [196, 172, 214],
};

const RED: Palette = Palette {
    background: [14, 14, 16],
    border: [237, 28, 36],
    title_band: [31, 31, 35],
    selected_band: [92, 22, 28],
    rule: [50, 50, 55],
    heading: [237, 28, 36],
    text: [232, 232, 234],
    dim: [140, 140, 148],
};

/// A colour from the launcher's "#RRGGBB".
fn hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 || !t.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&t[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// `a` moved `part` of the way to `b`.
fn mix(a: [u8; 3], b: [u8; 3], part: f32) -> [u8; 3] {
    let m = |x: u8, y: u8| {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * part)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

/// The look of any other skin of the launcher, from its accent and background: the accent for the rim and the
/// headings, the bands and lines the background tinted with it, light text.
fn derived(accent: [u8; 3], background: [u8; 3]) -> Palette {
    let text = [236, 236, 240];
    Palette {
        background,
        border: accent,
        title_band: mix(background, accent, 0.16),
        selected_band: mix(background, accent, 0.32),
        rule: mix(background, accent, 0.26),
        heading: accent,
        text,
        dim: mix(text, background, 0.40),
    }
}

/// Explicit launch colours take precedence over the legacy named themes.
fn pick_palette(skin: Option<[u8; 3]>, ground: Option<[u8; 3]>, theme: &str) -> Palette {
    match (skin, ground) {
        (Some(ACCENT), Some(INK)) => MOCHA,
        (Some([0xFF, 0xA8, 0x46]), Some([0x3A, 0x1A, 0x5C])) => PURPLE,
        (Some([0xED, 0x1C, 0x24]), Some([0x16, 0x16, 0x19])) => RED,
        (Some(accent), Some(background)) => derived(accent, background),
        _ if theme.trim().eq_ignore_ascii_case("red") => RED,
        _ if theme.trim().eq_ignore_ascii_case("purple") => PURPLE,
        _ => MOCHA,
    }
}

fn palette() -> &'static Palette {
    static PICK: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    PICK.get_or_init(|| {
        let colour = |name: &str| std::env::var(name).ok().and_then(|s| hex(&s));
        pick_palette(
            colour("VINT_THEME_ACCENT"),
            colour("VINT_THEME_BG"),
            &std::env::var("VINT_THEME").unwrap_or_default(),
        )
    })
}

#[test]
fn osd_typography_defaults_and_explicit_themes() {
    let default = pick_palette(None, None, "");
    assert_eq!(default.background, INK);
    assert_eq!(default.heading, ACCENT);
    let launch = pick_palette(hex("#CBA6F7"), hex("#151515"), "purple");
    assert_eq!(launch.text, [0xf8; 3]);
    assert_eq!(launch.heading, mocha::MAUVE);
    assert_eq!(launch.selected_band, mocha::SELECTED);
    assert_eq!(launch.rule, mocha::RULE);
    assert_eq!(
        pick_palette(None, None, " purple ").background,
        PURPLE.background
    );
    assert_eq!(pick_palette(None, None, "Red").heading, RED.heading);
    let custom = pick_palette(hex("#abC123"), hex("102030"), "red");
    assert_eq!(custom.heading, [0xab, 0xc1, 0x23]);
    assert_eq!(custom.background, [0x10, 0x20, 0x30]);
    let old = pick_palette(hex("ffa846"), hex("#3a1a5c"), "");
    assert_eq!(old.background, PURPLE.background);
}

/// The skin's accent (its headings' colour), for a panel's own marks: the F9 panel's "FPS".
pub(crate) fn accent() -> [u8; 3] {
    palette().heading
}

fn mocha_accents() -> bool {
    palette().background == INK && palette().heading == ACCENT
}

fn tone(tone: Tone) -> [u8; 3] {
    let mocha = mocha_accents();
    match tone {
        Tone::Heading => palette().heading,
        Tone::Text => palette().text,
        Tone::Dim => palette().dim,
        Tone::Value if mocha => mocha::VALUE,
        Tone::Now if mocha => mocha::NOW,
        Tone::Fixed if mocha => mocha::FIXED,
        Tone::Later if mocha => mocha::LATER,
        Tone::Rgb(colour) if mocha => mocha::label(colour),
        Tone::Value => [120, 220, 230],
        Tone::Fixed => [245, 140, 50],
        Tone::Now => [88, 200, 124],
        Tone::Later => [242, 184, 64],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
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
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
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

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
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
        char_width: vint_core::i18n::char_width,
        traditional_cjk: vint_core::i18n::language() == "zh-TW",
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
fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![
        if look.bare {
            [0; 3]
        } else {
            palette().background
        };
        (width * height) as usize
    ];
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
        fill(0, 0, width, one, palette().border);
        fill(0, height - one, width, height, palette().border);
        fill(0, 0, one, height, palette().border);
        fill(width - one, 0, width, height, palette().border);
    }
    let mut y = top(panel, &look);
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, palette().title_band),
            Band::Selected => fill(
                px(look.margin / 2),
                y0,
                width - px(look.margin / 2),
                y1,
                palette().selected_band,
            ),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(
                    px(look.margin),
                    line,
                    width - px(look.margin),
                    line + one,
                    palette().rule,
                );
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, palette().rule);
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
                fill(left, top, right, bottom, palette().rule);
                let along =
                    |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    let fill_colour = if mocha_accents() {
                        mocha::meter(colour, parts.len() == 1 && mark.is_none())
                    } else {
                        colour
                    };
                    fill(along(at), top, along(next), bottom, fill_colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    let tick = if mocha_accents() {
                        mocha::PAPER
                    } else {
                        [236, 236, 238]
                    };
                    fill(x, y0, x + one, y1, tick);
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

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Ten bits a channel, PQ on Rec.2020, for an HDR10 back buffer: display
    /// values are placed at paper white.
    Rgb10a2Pq,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    // Each colour is worked out once: a panel has a few hundred colours but
    // hundreds of thousands of pixels, and the HDR10 code took 9 powf a pixel
    // (with HDR on, every F3 refresh was a frame-time spike of tens of ms).
    let linear: [f32; 256] = std::array::from_fn(|v| linear(v as u8));
    let linear = |v: u8| linear[v as usize];
    let white = crate::hdr::paper_white();
    let mut pq_codes: std::collections::HashMap<[u8; 3], u32> = std::collections::HashMap::new();
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgb10a2Pq => {
                        // The panel is drawn as SDR display values: decode
                        // its sRGB, place them at paper white in Rec.2020, and
                        // write the PQ code.
                        let v = *pq_codes.entry([r, g, b]).or_insert_with(|| {
                            let (lr, lg, lb) = (linear(r), linear(g), linear(b));
                            let code = |nits: f32| {
                                (crate::hdr::pq_encode_nits(nits) * 1023.0)
                                    .round()
                                    .clamp(0.0, 1023.0) as u32
                            };
                            let r = (0.6274039 * lr + 0.329283 * lg + 0.0433131 * lb) * white;
                            let g = (0.0690973 * lr + 0.9195404 * lg + 0.0113623 * lb) * white;
                            let b = (0.0163914 * lr + 0.0880133 * lg + 0.8955953 * lb) * white;
                            code(r) | code(g) << 10 | code(b) << 20 | 3 << 30
                        });
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    look_of: impl FnOnce(&Panel) -> Option<Look>,
) -> Option<(u64, Picture, Look)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize]
            .panel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    let look = look_of(&panel)?;
    Some((number, raster(&panel, look), look))
}

#[cfg(test)]
pub(crate) fn check_pipeline_panel(panel: &Panel) {
    for row in &panel.rows {
        let mut end = 0;
        for span in &row.spans {
            assert!(span.column >= end, "overlap in {row:?}");
            end = span.column + vint_core::i18n::display_width(&span.text) as u16;
            assert!(end <= panel.columns, "overflow in {row:?}");
            end += 1;
        }
    }
    for scale in [0.75, 1.0, 1.5] {
        let picture = raster(panel, Look::corner(scale));
        if mocha_accents() {
            assert_eq!(picture.pixels[0], INK);
            assert!(picture.pixels.contains(&mocha::VALUE));
        }
        assert_eq!(
            picture.pixels.len(),
            (picture.width * picture.height) as usize
        );
        assert!(picture.pixels.iter().any(|p| *p == tone(Tone::Value)));
    }
}

#[test]
fn osd_typography_opaque_and_bare_fps_keep_the_same_grid() {
    let panel = Panel {
        columns: 11,
        rows: vec![Row {
            band: Band::Head,
            spans: vec![
                Span {
                    column: 0,
                    text: "48".into(),
                    tone: Tone::Heading,
                },
                Span {
                    column: 5,
                    text: "fps".into(),
                    tone: Tone::Text,
                },
            ],
        }],
    };
    for scale in [0.75, 1.0, 1.125, 1.5] {
        let look = Look::corner(scale);
        let opaque = raster(&panel, look);
        let bare = raster(&panel, Look { bare: true, ..look });
        let expected = (look.px(156), look.px(68));
        assert_eq!((opaque.width, opaque.height), expected);
        assert_eq!((bare.width, bare.height), expected);
        assert_eq!(opaque.pixels[0], palette().background);
        assert_eq!(bare.pixels[0], [0; 3]);
        let split = look.px(12 + 5 * CELL_W);
        let mut seen = [false; 2];
        for (i, &colour) in bare.pixels.iter().enumerate() {
            if colour != [0; 3] {
                let x = i as u32 % bare.width;
                seen[usize::from(x >= split)] = true;
            }
        }
        assert_eq!(seen, [true, true]);
    }
}

pub(crate) use copy::record;

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{Look, PLACES, Panel, Place, SLOTS, Texel, encode, picture, scale, size};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// A bare picture's text as runs of pixels (row, first, past last): only these are copied, so the frame
        /// shows between the letters.
        runs: Vec<(u32, u32, u32)>,
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// The scale the corner's panel is drawn at: the monitor's scale for
    /// text (its DPI over 96) times how much the picture is stretched into
    /// the window, so that the panel is as large on the screen as the
    /// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
    /// are 18 pixels, a little above the system's own text. In eighths, so
    /// that the panel's edges fall the same from one drawing to the next.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 {
            back_height as f32 / client_height as f32
        } else {
            1.0
        };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 3] = [const { Mutex::new(None) }; 3];

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        let texel = texel(format)?;
        // A ten-bit HDR10 back buffer holds PQ, so the panel's SDR values
        // are placed at paper white instead of written as PQ codes.
        let texel = if crate::hdr::hdr_active() && texel == Texel::Rgb10a2 {
            Texel::Rgb10a2Pq
        } else {
            texel
        };
        let buffers: Vec<ID3D12Resource> = PLACES
            .iter()
            .filter(|&&place| {
                SLOTS[place as usize]
                    .shown
                    .load(std::sync::atomic::Ordering::Acquire)
            })
            .filter_map(|&place| record_one(host, list, back, format, texel, width, height, place))
            .collect();
        (!buffers.is_empty()).then_some(buffers)
    }

    /// [`record`] for the panel at `place`.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
    ) -> Option<ID3D12Resource> {
        let mut drawn = DRAWN[place as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let output = (width, height, format.0);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn {
            output,
            buffer: None,
            number: 0,
            inset: 0,
            runs: Vec::new(),
        });
        let look_of = |panel: &Panel| match place {
            Place::Middle => {
                let s = scale(panel, width, height);
                (s > 0).then(|| Look::menu(s))
            }
            Place::Corner | Place::Top => {
                let look = Look {
                    bare: place == Place::Corner && super::perf::fps_only(),
                    ..Look::corner(corner_scale(height))
                };
                let (w, h) = size(panel, &look);
                (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height)
                    .then_some(look)
            }
        };
        if let Some((number, picture, look)) = picture(place, d.number, look_of) {
            let pitch = (picture.width as u64 * texel.bytes() as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(
                crate::hostmem::Pool::Upload,
                pitch * u64::from(picture.height),
            )?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
            // picture's rows, and nothing reads it yet.
            unsafe { encode(&picture, texel, data, pitch as usize) };
            d.buffer = Some((resource, footprint));
            d.number = number;
            d.inset = if place == Place::Middle {
                0
            } else {
                look.px(CORNER_INSET)
            };
            d.runs.clear();
            if look.bare {
                for y in 0..picture.height {
                    let row = &picture.pixels
                        [(y * picture.width) as usize..((y + 1) * picture.width) as usize];
                    let mut x = 0;
                    while x < picture.width {
                        if row[x as usize] == [0; 3] {
                            x += 1;
                            continue;
                        }
                        let start = x;
                        while x < picture.width && row[x as usize] != [0; 3] {
                            x += 1;
                        }
                        d.runs.push((y, start, x));
                    }
                }
            }
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let inset = d.inset;
        if f.Width + inset > width || f.Height + inset > height {
            return None;
        }
        let (x, y) = match place {
            Place::Middle => ((width - f.Width) / 2, (height - f.Height) / 2),
            Place::Corner => (inset, inset),
            Place::Top => ((width - f.Width) / 2, inset),
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: *footprint,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        if d.runs.is_empty() {
            unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
        }
        // ponytail: one copy per run of text pixels (a few hundred small copies); a blending draw if it ever shows.
        for &(row, x0, x1) in &d.runs {
            let src = D3D12_BOX {
                left: x0,
                top: row,
                front: 0,
                right: x1,
                bottom: row + 1,
                back: 1,
            };
            // SAFETY: as above; the box lies inside the footprint.
            unsafe { list.CopyTextureRegion(&to, x + x0, y + row, 0, &from, Some(&src)) };
        }
        Some(buffer.clone())
    }
}
