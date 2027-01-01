// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! VINT overlay geometry and top-centre notices. Keep notices clear of
//! either F9 panel, falling back to a free edge on small windows.

use std::borrow::Cow;
use std::fmt::Write as _;

use enginehook_text::t;

use crate::menu_view::{self, Align, Area, Font, Hints, Shape, Tone};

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
            Size::Small => 0.8,
            Size::Medium => 0.9,
            Size::Large => 1.0,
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

/// Something the port says for a while.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// VINT, 2026-12-30. Static identification on a benchmark flight only.
    Flight(&'static str),
    /// Pipeline preparation jobs this run and distinct pipelines held.
    /// VINT, 2027-01-01. `waits`: the main menu takes no input until they are
    /// done, and whose skip the panel names.
    Pipelines { done: u64, total: u64, known: u64, waits: Option<Hints> },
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
    const KINDS: usize = 6;

    const fn kind(&self) -> usize {
        match self {
            Notice::Pipelines { .. } => 0,
            Notice::Loading { .. } => 1,
            Notice::Recording { .. } => 2,
            Notice::Saved(_) => 3,
            Notice::NotSaved => 4,
            Notice::Flight(_) => 5,
        }
    }

    /// The colour of its mark: work going on, done, wrong.
    const fn tone(&self) -> Tone {
        match self {
            Notice::Pipelines { .. } | Notice::Loading { .. } => Tone::Accent,
            Notice::Flight(_) | Notice::Saved(_) => Tone::Now,
            Notice::Recording { .. } => Tone::Bad,
            Notice::NotSaved => Tone::Warn,
        }
    }

    /// Its words in the language in use, and its figures after them.
    pub fn words(&self) -> (Cow<'static, str>, String) {
        let mut value = String::new();
        let label = match self {
            Notice::Flight(label) => return (Cow::Borrowed(*label), value),
            Notice::Pipelines { done, total, .. } => {
                if *total > 0 {
                    let _ = write!(value, "{done} / {total}");
                }
                t::HUD_PIPELINES
            }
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

/// Whose keys a notice names now: as the F10 menu does, for the device used
/// last.
pub fn hints(by_pad: bool) -> Hints {
    menu_view::hints(by_pad)
}

/// What is drawn on one output.
#[derive(Clone, Debug, PartialEq)]
pub struct Hud<'a> {
    pub corner: Corner,
    pub size: Size,
    pub notices: &'a [Notice],
    /// The performance panel's reserved size in its current corner.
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
    // The expanded panel takes almost the entire height at its largest.
    // Limit the DPI boost so all three user sizes stay distinct.
    let height = output.1 as f32 / DRAWN_FOR;
    height.max(windows.min(height * 1.05)) * size.panel()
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
    tall: f32,
    shapes: Vec<Shape>,
}

impl Plate {
    fn new() -> Plate {
        Plate { wide: 0.0, tall: PLATE, shapes: Vec::new() }
    }

    fn text(&mut self, x: f32, align: Align, most: f32, font: Font, tone: Tone, text: impl Into<Cow<'static, str>>) {
        self.shapes.push(Shape::Text { x, y: BASE, align, most, font, tone, text: text.into() });
    }
}

// Match VINT's 50-column top panel (12-pixel cells and margins).
const PROGRESS_WIDTH: f32 = 624.0;

/// Fit the progress panel beside F9 on narrow windows, including large DPI.
pub fn picture_scale(hud: &Hud<'_>, output: (u32, u32), windows: f32) -> f32 {
    let wanted = scale(output, windows, hud.size);
    if !hud.notices.iter().any(|n| matches!(n, Notice::Pipelines { .. })) {
        return wanted;
    }
    let side = hud.panel.map_or(0, |(w, _)| w);
    let spare = output.0.saturating_sub(side + 2 * margin(output, windows));
    wanted.min((spare as f32 / (PROGRESS_WIDTH + BETWEEN)).max(0.1))
}

/// Two equal-height rows separated by a four-pixel meter. Keep the labels
/// and right-aligned digits on the same baseline as the count grows.
fn progress(label: Cow<'static, str>, value: String, done: u64, total: u64, known: u64) -> Plate {
    const INSET: f32 = 12.0;
    const WIDTH: f32 = PROGRESS_WIDTH - 2.0 * INSET;
    const ROW: f32 = 25.0;
    const METER: f32 = 4.0;
    const STEP: f32 = ROW + METER + 3.0;
    let mut plate = Plate { wide: PROGRESS_WIDTH, tall: 2.0 * INSET + ROW + STEP, shapes: Vec::with_capacity(6) };
    let track = Area::new(INSET, INSET + ROW + 1.0, WIDTH, METER);
    plate.shapes.push(Shape::Fill { area: track, radius: 0.0, tone: Tone::Rule });
    if total != 0 && done != 0 {
        let w = WIDTH * done.min(total) as f32 / total as f32;
        plate.shapes.push(Shape::Fill { area: Area { w, ..track }, radius: 0.0, tone: Tone::Accent });
    }
    let rows = [(label, value), (Cow::Borrowed(t::HUD_KNOWN_PIPELINES.get()), known.to_string())];
    for (i, (text, count)) in rows.into_iter().enumerate() {
        let y = INSET + 18.5 + i as f32 * STEP;
        let font = Font::Title;
        plate.shapes.push(Shape::Text { x: INSET, y, align: Align::Left, most: WIDTH * 0.55, font, tone: Tone::Text, text });
        plate.shapes.push(Shape::Text {
            x: INSET + WIDTH, y, align: Align::Right, most: WIDTH * 0.44, font, tone: Tone::Accent, text: count.into(),
        });
    }
    plate
}

/// Who waits for the progress: a dim line under it, and at its right end the
/// key that skips, drawn as the F10 menu names its own.
fn waiting(plate: &mut Plate, hints: Hints, measure: &mut dyn FnMut(Font, &str) -> f32) {
    const INSET: f32 = 12.0;
    const ROW: f32 = 24.0;
    const CHIP: f32 = 20.0;
    const FONT: Font = Font::Body;
    let y = plate.tall + 7.0;
    plate.tall += ROW;
    let key = match hints {
        Hints::Keyboard => t::HUD_KEY_SKIP.get(),
        pad => menu_view::pad_label(t::F10_PAD_B.get(), pad),
    };
    let does = t::HUD_HOLD_TO_SKIP.get();
    let (key_wide, does_wide) = (measure(FONT, key), measure(FONT, does));
    let right = plate.wide - INSET;
    let chip = right - does_wide - 6.0 - key_wide - 10.0;
    plate.shapes.push(Shape::Fill { area: Area::new(chip, y - 15.0, key_wide + 10.0, CHIP), radius: 0.0, tone: Tone::Field });
    let mut text = |x: f32, align, most, tone, text: &'static str| {
        plate.shapes.push(Shape::Text { x, y, align, most, font: FONT, tone, text: text.into() });
    };
    text(INSET, Align::Left, chip - INSET - 12.0, Tone::Dim, t::HUD_MENU_WAITS.get());
    text(chip + 5.0, Align::Left, key_wide + 1.0, Tone::Accent, key);
    text(right, Align::Right, does_wide + 1.0, Tone::Dim, does);
}

fn notice(notice: &Notice, kept: &mut Kept, measure: &mut dyn FnMut(Font, &str) -> f32) -> Plate {
    const WORDS: f32 = 15.0;
    let (label, value) = notice.words();
    if let Notice::Pipelines { done, total, known, waits } = *notice {
        let mut plate = progress(label, value, done, total, known);
        if let Some(hints) = waits {
            waiting(&mut plate, hints, measure);
        }
        return plate;
    }
    let mut plate = Plate::new();
    plate.shapes.push(Shape::Fill { area: Area::new(0.0, 0.0, 3.0, PLATE), radius: 0.0, tone: notice.tone() });
    let most = WIDEST - WORDS - PAD;
    let label_wide = measure(Font::Title, &label).min(most);
    plate.text(WORDS, Align::Left, label_wide + 1.0, Font::Title, Tone::Text, label);
    plate.wide = WORDS + label_wide + PAD;
    if !value.is_empty() {
        let font = Font::Strong;
        let room = &mut kept.room[notice.kind()];
        *room = room.max(measure(font, &template(&value, ""))).min((most - label_wide - 6.0).max(0.0));
        plate.wide += 6.0 + *room;
        plate.text(plate.wide - PAD, Align::Right, *room + 1.0, font, Tone::Text, value);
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
    let k = picture_scale(hud, output, windows);
    if kept.scale != k {
        *kept = Kept { scale: k, ..Kept::default() };
    }
    for kind in 0..Notice::KINDS {
        if !hud.notices.iter().any(|n| n.kind() == kind) {
            kept.room[kind] = 0.0;
        }
    }
    let mut plates: Vec<Plate> = Vec::with_capacity(hud.notices.len());
    plates.extend(hud.notices.iter().map(|n| notice(n, kept, measure)));
    if plates.is_empty() {
        return None;
    }
    // Whole pixels for every plate, so that none is blurred.
    let px = |units: f32| (units * k).round().max(1.0);
    let between = px(BETWEEN);
    let wide = plates.iter().map(|p| px(p.wide)).fold(0.0, f32::max);
    let high = plates.iter().map(|p| px(p.tall)).sum::<f32>() + between * (plates.len() - 1) as f32;
    let size = (wide as u32, high as u32);
    let margin = margin(output, windows);
    let inset = margin + hud.panel.map_or(0, |(w, _)| w) + between as u32;
    let centred = size.0.saturating_add(2 * inset) <= output.0;
    let after = match hud.panel {
        None => (0, 0),
        Some((panel_wide, panel_high)) => {
            let under = panel_high + between as u32;
            if margin * 2 + under + size.1 <= output.1 { (0, under) } else { (panel_wide + between as u32, 0) }
        }
    };
    let at = if centred { ((output.0 - size.0) / 2, margin) } else { place(hud.corner, output, size, margin, after) };
    let mut offset = 0.0;
    for plate in plates {
        let tall = px(plate.tall);
        let row = if !centred && hud.corner.bottom() { high - offset - tall } else { offset };
        offset += tall + between;
        let own = px(plate.wide);
        let left = if centred { ((wide - own) / 2.0).round() } else if hud.corner.right() { wide - own } else { 0.0 };
        let (x, y) = (left / k, row / k);
        shapes.push(Shape::Fill { area: Area::new(x, y, own / k, tall / k), radius: 0.0, tone: Tone::Plate });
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
