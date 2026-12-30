//! The frame counter and the notices over the game's picture, as shapes: what
//! the player chose ([`Corner`], [`Size`], [`Level`]), how large it is on an
//! output ([`scale`]) and where each plate stands ([`build`]). No device and
//! no font here: the widths of the letters are asked of the caller, which
//! draws the shapes with the F10 menu's canvas and colours.
//!
//! One place: the counter stands in the player's corner and the notices next
//! to it, away from the corner (under it at the top, over it at the bottom),
//! so a notice never covers the counter. With the detailed panel in the corner
//! the notices stand after the panel, or beside it where the output is too low.

use std::borrow::Cow;
use std::fmt::Write as _;

use enginehook_text::{m, t};

use crate::menu_view::{Align, Area, Font, Shape, Tone};

/// The corner of the output the counter stands in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    pub const fn key(self) -> &'static str {
        match self {
            Corner::TopLeft => "top_left",
            Corner::TopRight => "top_right",
            Corner::BottomLeft => "bottom_left",
            Corner::BottomRight => "bottom_right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Corner::TopLeft => t::F10_CORNER_TOP_LEFT.get(),
            Corner::TopRight => t::F10_CORNER_TOP_RIGHT.get(),
            Corner::BottomLeft => t::F10_CORNER_BOTTOM_LEFT.get(),
            Corner::BottomRight => t::F10_CORNER_BOTTOM_RIGHT.get(),
        }
    }

    pub const fn right(self) -> bool {
        matches!(self, Corner::TopRight | Corner::BottomRight)
    }

    pub const fn bottom(self) -> bool {
        matches!(self, Corner::BottomLeft | Corner::BottomRight)
    }

    pub const fn index(self) -> u8 {
        self as u8
    }

    pub const fn from_index(index: u8) -> Corner {
        Corner::ALL[(index & 3) as usize]
    }
}

/// How large the counter, the notices and the detailed panel are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    pub const ALL: [Size; 3] = [Size::Small, Size::Medium, Size::Large];

    pub const fn key(self) -> &'static str {
        match self {
            Size::Small => "small",
            Size::Medium => "medium",
            Size::Large => "large",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Size::Small => t::F10_SIZE_SMALL.get(),
            Size::Medium => t::F10_SIZE_MEDIUM.get(),
            Size::Large => t::F10_SIZE_LARGE.get(),
        }
    }

    /// The size the older `overlay_scale` (1 to 3) stood for.
    pub const fn of_scale(scale: u8) -> Size {
        match scale {
            1 => Size::Small,
            2 => Size::Medium,
            _ => Size::Large,
        }
    }

    /// The counter and the notices against their drawn size: the figures are
    /// 14, 18 and 24 pixels on an output 1080 pixels high.
    pub const fn factor(self) -> f32 {
        match self {
            Size::Small => 0.9,
            Size::Medium => 1.2,
            Size::Large => 1.6,
        }
    }

    /// The detailed panel against its drawn size.
    pub const fn panel(self) -> f32 {
        match self {
            Size::Small => 0.85,
            Size::Medium => 1.0,
            Size::Large => 1.2,
        }
    }

    pub const fn index(self) -> u8 {
        self as u8
    }

    pub const fn from_index(index: u8) -> Size {
        match index {
            0 => Size::Small,
            1 => Size::Medium,
            _ => Size::Large,
        }
    }
}

/// What the small counter shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Frames a second.
    Fps,
    /// And the frame's time and the rate over the slowest hundredth.
    Details,
}

/// The counter's figures; `None`: not known yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    /// The mean time of the last second's frames, milliseconds.
    pub ms: Option<f32>,
    /// Frames a second over the slowest hundredth of the last minute.
    pub low: Option<f32>,
}

/// Something the port says for a while.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Shaders are compiled before they are needed: how many are left of how many.
    Compiling { left: u64, of: u64 },
    /// The game asked for pipelines that are being made now.
    Pipelines { making: u64 },
    /// The compiling has just ended.
    Ready,
    /// No frame of the game for this long.
    Loading { seconds: u32 },
    /// A frame log is being recorded, for this long.
    Recording { seconds: u64 },
    /// A frame log was written under this name.
    Saved(String),
    /// A frame log was not written.
    NotSaved,
}

impl Notice {
    /// Kinds of notice: each keeps the width of its own value.
    const KINDS: usize = 7;

    const fn kind(&self) -> usize {
        match self {
            Notice::Compiling { .. } => 0,
            Notice::Pipelines { .. } => 1,
            Notice::Ready => 2,
            Notice::Loading { .. } => 3,
            Notice::Recording { .. } => 4,
            Notice::Saved(_) => 5,
            Notice::NotSaved => 6,
        }
    }

    /// The colour of its mark: work going on, done, wrong.
    const fn tone(&self) -> Tone {
        match self {
            Notice::Compiling { .. } | Notice::Pipelines { .. } | Notice::Loading { .. } => Tone::Accent,
            Notice::Ready | Notice::Saved(_) => Tone::Now,
            Notice::Recording { .. } => Tone::Bad,
            Notice::NotSaved => Tone::Warn,
        }
    }

    /// Its words in the language in use, and its figures after them.
    pub fn words(&self) -> (Cow<'static, str>, String) {
        let mut value = String::new();
        let label = match self {
            Notice::Compiling { left, of } => {
                let done = of.saturating_sub(*left);
                value = m::hud_left(&thousands(*left));
                let _ = write!(value, " · {}%", done * 100 / (*of).max(1));
                t::HUD_COMPILING
            }
            Notice::Pipelines { making } => {
                value = thousands(*making);
                t::HUD_PIPELINES
            }
            Notice::Ready => t::HUD_READY,
            Notice::Loading { seconds } => {
                let _ = write!(value, "{seconds} s");
                t::HUD_LOADING
            }
            Notice::Recording { seconds } => {
                let _ = write!(value, "{}:{:02}", seconds / 60, seconds % 60);
                t::HUD_RECORDING
            }
            Notice::Saved(name) => {
                value.push_str(name);
                t::HUD_SAVED
            }
            Notice::NotSaved => t::HUD_NOT_SAVED,
        };
        (Cow::Borrowed(label.get()), value)
    }
}

/// `12345` as `12,345`.
pub fn thousands(n: u64) -> String {
    match (n / 1_000_000, n / 1000 % 1000, n % 1000) {
        (0, 0, n) => format!("{n}"),
        (0, k, n) => format!("{k},{n:03}"),
        (m, k, n) => format!("{m},{k:03},{n:03}"),
    }
}

/// What is drawn on one output.
#[derive(Clone, Debug, PartialEq)]
pub struct Hud<'a> {
    pub corner: Corner,
    pub size: Size,
    /// The small counter, when it is on.
    pub counter: Option<(Level, Rates)>,
    pub notices: &'a [Notice],
    /// The detailed panel's width and height in pixels, when it stands in the
    /// corner in the counter's place (it is drawn by its own code).
    pub panel: Option<(u32, u32)>,
}

/// The size of an output 1080 pixels high at a Windows scaling of 100 %.
const DRAWN_FOR: f32 = 1080.0;
/// The share of the Windows scaling (1.0 = 100 %) the picture is never under:
/// a small window on a dense screen stays readable.
const OF_WINDOWS: f32 = 0.75;
/// The smallest scale: the figures are never under 12 pixels.
const LEAST: f32 = 0.8;

/// The plates' height, the room left and right of their words, their corners'
/// radius and the room between two plates, in units (pixels at scale 1).
pub const PLATE: f32 = 28.0;
const PAD: f32 = 10.0;
const RADIUS: f32 = 7.0;
const BETWEEN: f32 = 6.0;
/// The distance from the output's corner, at [`base`].
pub const MARGIN: f32 = 16.0;
/// The baseline of a plate's words.
const BASE: f32 = 19.5;
/// The widest a notice is.
const WIDEST: f32 = 560.0;
/// The size of the counter's figures in units ([`Font::Title`]).
pub const FIGURE: f32 = 15.0;

/// The scale an output of this size on a monitor at this Windows scaling
/// (1.0 = 100 %) is drawn at before the player's size: its height against
/// 1080 pixels, and never under three quarters of the Windows scaling. The
/// width does not count, so a wide screen draws as large as a 16:9 one of
/// its height.
pub fn base(output: (u32, u32), windows: f32) -> f32 {
    (output.1 as f32 / DRAWN_FOR).max(OF_WINDOWS * windows)
}

/// The scale of the counter and the notices: pixels to a unit.
pub fn scale(output: (u32, u32), windows: f32, size: Size) -> f32 {
    (base(output, windows) * size.factor()).max(LEAST)
}

/// The detailed panel's scale before its own limits: it is drawn for an
/// output 1080 pixels high and follows the same two measures.
pub fn panel_scale(output: (u32, u32), windows: f32, size: Size) -> f32 {
    (output.1 as f32 / DRAWN_FOR).max(windows) * size.panel()
}

/// The distance from the output's corner in pixels.
pub fn margin(output: (u32, u32), windows: f32) -> u32 {
    (MARGIN * base(output, windows)).round() as u32
}

/// The place of something `own` pixels large in `corner` of `output`,
/// `margin` from its edges and `after` further along each.
pub fn place(corner: Corner, output: (u32, u32), own: (u32, u32), margin: u32, after: (u32, u32)) -> (u32, u32) {
    let along = |whole: u32, own: u32, far: bool, after: u32| {
        let near = margin + after;
        if far { whole.saturating_sub(near + own) } else { near.min(whole.saturating_sub(own)) }
    };
    (along(output.0, own.0, corner.right(), after.0), along(output.1, own.1, corner.bottom(), after.1))
}

/// Where a built picture goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Laid {
    /// Pixels to a unit.
    pub scale: f32,
    /// The picture's top left corner and size, in pixels.
    pub at: (u32, u32),
    pub size: (usize, usize),
}

/// The widths the notices' figures had, so that a plate does not change its
/// width with every figure: a value's room only grows while its notice is up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    scale: f32,
    room: [f32; Notice::KINDS],
}

/// `text` with every digit as the widest one: figures of the same length are
/// the same width.
fn template(text: &str, least: &str) -> String {
    let made: String = text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    if made.chars().count() < least.chars().count() { least.to_owned() } else { made }
}

/// One plate before it is placed: its width and its shapes from its own left
/// top corner.
struct Plate {
    wide: f32,
    shapes: Vec<Shape>,
}

impl Plate {
    fn new() -> Plate {
        Plate { wide: 0.0, shapes: Vec::new() }
    }

    fn text(&mut self, x: f32, align: Align, most: f32, font: Font, tone: Tone, text: impl Into<Cow<'static, str>>) {
        self.shapes.push(Shape::Text { x, y: BASE, align, most, font, tone, text: text.into() });
    }
}

/// A figure, or a dash while it is not known.
fn figure(value: Option<f32>, decimals: usize) -> String {
    match value.filter(|v| v.is_finite() && *v >= 0.0) {
        Some(v) => format!("{v:.decimals$}"),
        None => "-".to_owned(),
    }
}

fn counter(level: Level, rates: Rates, measure: &mut dyn FnMut(Font, &str) -> f32) -> Plate {
    let fps = rates.ms.filter(|ms| *ms > 0.0).map(|ms| 1000.0 / ms);
    let low: Cow<'static, str> = Cow::Borrowed(t::HUD_LOW.get());
    let parts: [(String, &str, Cow<'static, str>); 3] = [
        (figure(fps, 0), "000", Cow::Borrowed("FPS")),
        (figure(rates.ms, 1), "00.0", Cow::Borrowed("ms")),
        (figure(rates.low, 0), "000", low),
    ];
    let shown = match level {
        Level::Fps => 1,
        Level::Details => 3,
    };
    let mut plate = Plate::new();
    let mut x = PAD;
    for (i, (value, least, label)) in parts.into_iter().take(shown).enumerate() {
        if i > 0 {
            // A hairline between two figures.
            plate.shapes.push(Shape::Fill { area: Area::new(x + 9.0, 8.0, 1.0, PLATE - 16.0), radius: 0.0, tone: Tone::Rule });
            x += 19.0;
        }
        // The figure ends where the widest of its length would: it does not
        // move when it changes.
        let room = measure(Font::Title, &template(&value, least));
        plate.text(x + room, Align::Right, room + PAD, Font::Title, Tone::Text, value);
        x += room + 5.0;
        let wide = measure(Font::Small, &label);
        plate.text(x, Align::Left, wide + 1.0, Font::Small, Tone::Dim, label);
        x += wide;
    }
    plate.wide = x + PAD;
    plate
}

fn notice(notice: &Notice, kept: &mut Kept, measure: &mut dyn FnMut(Font, &str) -> f32) -> Plate {
    const MARK: f32 = 8.0;
    const WORDS: f32 = 19.0;
    let (label, value) = notice.words();
    let mut plate = Plate::new();
    plate.shapes.push(Shape::Fill { area: Area::new(MARK, 8.0, 3.0, PLATE - 16.0), radius: 1.5, tone: notice.tone() });
    let most = WIDEST - WORDS - PAD;
    let label_wide = measure(Font::Body, &label).min(most);
    plate.text(WORDS, Align::Left, label_wide + 1.0, Font::Body, Tone::Text, label);
    plate.wide = WORDS + label_wide + PAD;
    if !value.is_empty() {
        let room = &mut kept.room[notice.kind()];
        *room = room.max(measure(Font::Strong, &template(&value, ""))).min((most - label_wide - 6.0).max(0.0));
        plate.wide += 6.0 + *room;
        plate.text(plate.wide - PAD, Align::Right, *room + 1.0, Font::Strong, Tone::Text, value);
    }
    plate
}

/// Lays `hud` out on `output` (a monitor at `windows` scaling): its shapes in
/// `shapes`, in units from the picture's own corner, and where the picture
/// goes; `None`: there is nothing to draw. `measure` answers the width of a
/// line in units at the scale it is given first ([`scale`]).
pub fn build(
    hud: &Hud<'_>,
    output: (u32, u32),
    windows: f32,
    kept: &mut Kept,
    measure: &mut dyn FnMut(Font, &str) -> f32,
    shapes: &mut Vec<Shape>,
) -> Option<Laid> {
    shapes.clear();
    let k = scale(output, windows, hud.size);
    if kept.scale != k {
        *kept = Kept { scale: k, ..Kept::default() };
    }
    for kind in 0..Notice::KINDS {
        if !hud.notices.iter().any(|n| n.kind() == kind) {
            kept.room[kind] = 0.0;
        }
    }
    // From the corner outward: the counter, then the notices.
    let mut plates: Vec<Plate> = Vec::with_capacity(1 + hud.notices.len());
    if let (Some((level, rates)), None) = (hud.counter, hud.panel) {
        plates.push(counter(level, rates, measure));
    }
    plates.extend(hud.notices.iter().map(|n| notice(n, kept, measure)));
    if plates.is_empty() {
        return None;
    }
    // Whole pixels for every plate, so that none is blurred.
    let px = |units: f32| (units * k).round().max(1.0);
    let (tall, between) = (px(PLATE), px(BETWEEN));
    let wide = plates.iter().map(|p| px(p.wide)).fold(0.0, f32::max);
    let high = tall * plates.len() as f32 + between * (plates.len() - 1) as f32;
    let size = (wide as u32, high as u32);
    let margin = margin(output, windows);
    // After the panel along the output's side, or beside it where that side is
    // too short.
    let after = match hud.panel {
        None => (0, 0),
        Some((panel_wide, panel_high)) => {
            let under = panel_high + between as u32;
            if margin * 2 + under + size.1 <= output.1 { (0, under) } else { (panel_wide + between as u32, 0) }
        }
    };
    let at = place(hud.corner, output, size, margin, after);
    for (i, plate) in plates.into_iter().enumerate() {
        let row = if hud.corner.bottom() { (size.1 as f32 - tall) - i as f32 * (tall + between) } else { i as f32 * (tall + between) };
        let own = px(plate.wide);
        let left = if hud.corner.right() { wide - own } else { 0.0 };
        let (x, y) = (left / k, row / k);
        // The edge, then the ground inside it: one pixel of edge at any scale.
        let hair = k.floor().max(1.0) / k;
        shapes.push(Shape::Fill { area: Area::new(x, y, own / k, tall / k), radius: RADIUS, tone: Tone::Edge });
        shapes.push(Shape::Fill {
            area: Area::new(x + hair, y + hair, own / k - 2.0 * hair, tall / k - 2.0 * hair),
            radius: RADIUS - hair,
            tone: Tone::Plate,
        });
        for shape in plate.shapes {
            shapes.push(match shape {
                Shape::Fill { area, radius, tone } => Shape::Fill { area: Area::new(area.x + x, area.y + y, area.w, area.h), radius, tone },
                Shape::Text { x: tx, y: ty, align, most, font, tone, text } => Shape::Text { x: tx + x, y: ty + y, align, most, font, tone, text },
                clip @ Shape::Clip(_) => clip,
            });
        }
    }
    Some(Laid { scale: k, at, size: (size.0 as usize, size.1 as usize) })
}

/// The heights in pixels of the counter's figures and of its plate on an
/// output, for the documents and the tests.
pub fn heights(output: (u32, u32), windows: f32, size: Size) -> (u32, u32) {
    let k = scale(output, windows, size);
    ((FIGURE * k).round() as u32, (PLATE * k).round() as u32)
}

#[cfg(test)]
#[path = "tests/hud.rs"]
mod tests;
