// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The panel's layout: [`Figures`] to a picture. Sizes are written for an
//! output 1080 pixels high and scaled as one ([`scale`]).

use std::fmt::Write as _;

use vint_osd::mocha;

use super::canvas::{Area, Canvas, Face, Ink, Paint};
use super::figures::{Figures, PC_FULL, THREAD_FULL, gib, limit, pad_line};

/// The panel at scale 1. The height never changes with the figures.
pub const WIDTH: f32 = 348.0;
const COMPACT: (f32, f32) = (WIDTH, 327.0);
pub const HEIGHT: f32 = 938.0;
/// The most of the output's height the panel may take.
const MOST: f32 = 0.86;

const PAD: f32 = 16.0;
const RIGHT: f32 = WIDTH - PAD;
const INNER: f32 = WIDTH - 2.0 * PAD;

/// The panel's colours and letters, also the settings menu's.
pub const fn colour(rgb: [u8; 3]) -> Paint {
    Paint(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]), 1.0)
}

pub const FOCUS_EDGE: Paint = colour(mocha::FOCUS_EDGE);

pub fn focus_band(position: f32) -> Paint {
    colour(mocha::focus_band(position))
}

pub const GROUND: Paint = colour(mocha::INK);
pub const EDGE: Paint = colour(mocha::RULE);
pub const RULE: Paint = Paint(EDGE.0, 0.85);
pub const TRACK: Paint = Paint(TEXT.0, 0.13);
pub const TEXT: Paint = colour(mocha::PAPER);
pub const DIM: Paint = colour(mocha::DIM);
pub const ACCENT: Paint = colour(mocha::ACCENT);
pub const NOW: Paint = colour(mocha::NOW);
pub const WARN: Paint = colour(mocha::LATER);
pub const BAD: Paint = colour(mocha::RED);
const BAR: Paint = colour(mocha::SKY);
const NAME: Paint = colour(mocha::SKY);
const READING: Paint = colour(mocha::PEACH);
const HITCH: Paint = colour(mocha::PINK);

const OWNERS: [(&str, Paint); 5] = [
    ("Textures", colour(mocha::BLUE)),
    ("Geometry, buffers", colour(mocha::GREEN)),
    ("Written by the GPU", colour(mocha::SKY)),
    ("Ray tracing", colour(mocha::MAUVE)),
    ("Other", DIM),
];

/// The scale for an output of this size: the `wanted` one (the output's
/// height, the monitor's Windows scaling and the player's size, which the
/// settings know), never past [`MOST`] of the height.
pub fn scale(output: (u32, u32), wanted: f32) -> f32 {
    let height = output.1 as f32;
    wanted.min(height * MOST / HEIGHT).min(output.0 as f32 * 0.6 / WIDTH).max(0.1)
}

/// The picture's size in pixels at `scale`, and its place in the output.
pub fn extent(scale: f32) -> (usize, usize) {
    ((WIDTH * scale).round() as usize, (HEIGHT * scale).round() as usize)
}

pub fn compact_extent(scale: f32) -> (usize, usize) {
    ((COMPACT.0 * scale).round() as usize, (COMPACT.1 * scale).round() as usize)
}

/// The graph's width in pixels: one slice of time for each.
pub fn graph_slices(scale: f32) -> usize {
    ((INNER - GUTTER) * scale).round() as usize
}

/// Left of the graph, for the guide line's label.
const GUTTER: f32 = 30.0;

/// Frame times worth a guide line: 240 down to 10 frames a second.
const GUIDES: [f32; 10] = [4.2, 6.9, 8.3, 11.1, 16.7, 25.0, 33.3, 50.0, 66.7, 100.0];

/// The guide nearest to `ms`, by ratio.
pub fn guide(ms: f32) -> f32 {
    let far = |g: f32| (g / ms.max(0.1)).ln().abs();
    GUIDES.into_iter().min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or(16.7)
}

struct Sheet<'a> {
    canvas: &'a mut Canvas,
    ink: &'a mut Ink,
    k: f32,
    text: String,
}

pub const SMALL: (f32, bool) = (12.0, false);
pub const BODY: (f32, bool) = (13.5, false);
pub const VALUE: (f32, bool) = (13.5, true);
pub const TITLE: (f32, bool) = (15.0, true);

impl Sheet<'_> {
    fn face(&self, (size, strong): (f32, bool)) -> Face {
        Face { px: (size * self.k).round().max(1.0) as u16, strong, display: false }
    }

    fn width(&mut self, font: (f32, bool), text: &str) -> f32 {
        let face = self.face(font);
        self.ink.width(face, text) / self.k
    }

    /// Condensed VINT captions, separate from the tabular numerals.
    fn caption(&mut self, x: f32, y: f32, size: f32, text: &str, paint: Paint) {
        let face = Face { display: true, ..self.face((size, false)) };
        self.canvas.text(self.ink, face, x * self.k, y * self.k, text, paint);
    }

    /// Text from `x`, its baseline at `y`; returns where it ends.
    fn left(&mut self, x: f32, y: f32, font: (f32, bool), text: &str, paint: Paint) -> f32 {
        let face = self.face(font);
        self.canvas.text(self.ink, face, x * self.k, y * self.k, text, paint);
        x + self.ink.width(face, text) / self.k
    }

    /// Text ending at `x`; returns where it starts.
    fn right(&mut self, x: f32, y: f32, font: (f32, bool), text: &str, paint: Paint) -> f32 {
        let from = x - self.width(font, text);
        self.left(from, y, font, text, paint);
        from
    }

    /// [`Sheet::right`] with a formatted value, in the sheet's one string.
    fn value(&mut self, x: f32, y: f32, font: (f32, bool), value: std::fmt::Arguments<'_>, paint: Paint) -> f32 {
        let mut text = std::mem::take(&mut self.text);
        text.clear();
        let _ = text.write_fmt(value);
        let from = self.right(x, y, font, &text, paint);
        self.text = text;
        from
    }

    fn area(&self, x: f32, y: f32, w: f32, h: f32) -> Area {
        Area { x: x * self.k, y: y * self.k, w: w * self.k, h: h * self.k }
    }

    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, paint: Paint) {
        let area = self.area(x, y, w, h);
        self.canvas.fill(area, r * self.k, paint);
    }

    /// A hairline on whole pixels.
    fn rule(&mut self, x: f32, y: f32, w: f32, paint: Paint) {
        let thick = self.k.floor().max(1.0);
        let area = Area { x: (x * self.k).round(), y: (y * self.k).round(), w: (w * self.k).round(), h: thick };
        self.canvas.fill(area, 0.0, paint);
    }

    /// `text` over at most two lines of `w`, broken at spaces.
    fn lines(&mut self, x: f32, y: f32, w: f32, step: f32, text: &str, paint: Paint) -> usize {
        let mut line = String::new();
        let mut row = 0;
        for word in text.split(' ') {
            let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if self.width(SMALL, &longer) > w && row == 0 && !line.is_empty() {
                self.left(x, y, SMALL, &line, paint);
                row = 1;
                line = word.to_owned();
            } else {
                line = longer;
            }
        }
        self.left(x, y + row as f32 * step, SMALL, &line, paint);
        row + 1
    }
}

/// Draws the panel into `canvas` at `scale`.
pub fn draw(canvas: &mut Canvas, ink: &mut Ink, f: &Figures, version: &str, scale: f32) {
    let (width, height) = if f.about.compact { compact_extent(scale) } else { extent(scale) };
    canvas.start(width, height);
    let mut s = Sheet { canvas, ink, k: scale, text: String::new() };
    s.canvas.fill(Area { x: 0.0, y: 0.0, w: width as f32, h: height as f32 }, 0.0, Paint(GROUND.0, f.about.opacity));
    // The entire compact image is also the top of expanded, pixel for pixel.
    compact(&mut s, f);
    if f.about.compact {
        return;
    }
    details(&mut s, f, version);
    frame_time(&mut s, f);
    limits(&mut s, f);
    loads(&mut s, f);
    video_memory(&mut s, f);
    system_memory(&mut s, f);
    pipelines(&mut s, f);
    parts(&mut s, f);
}

fn pacing(s: &mut Sheet<'_>, f: &Figures, right: f32, y: f32) {
    s.caption(PAD, y, 16.0, "VARIANCE", NAME);
    match f.frames.variance {
        Some(v) => s.value(right, y, VALUE, format_args!("{v:.2} ms\u{b2}"), READING),
        None => s.right(right, y, VALUE, "-", DIM),
    };
}

fn stutters(s: &mut Sheet<'_>, f: &Figures, right: f32, y: f32) {
    s.caption(PAD, y, 16.0, "STUTTER", NAME);
    match f.frames.stutters {
        Some((count, share)) => s.value(right, y, VALUE, format_args!("{share:.1}%  ({count})"), if share >= 1.0 { HITCH } else { READING }),
        None => s.right(right, y, VALUE, "-", DIM),
    };
}

fn compact(s: &mut Sheet<'_>, f: &Figures) {
    let right = COMPACT.0 - PAD;
    let inner = right - PAD;
    let frames = &f.frames;
    let rate = frames.mean.filter(|ms| *ms > 0.0).map(|ms| format!("{:.0}", 1000.0 / ms)).unwrap_or_else(|| "-".into());
    let end = s.left(PAD, 40.0, (38.0, true), &rate, TEXT);
    s.caption(end + 7.0, 40.0, 22.0, "FPS", ACCENT);
    if let (Some(ms), Some(extra)) = (frames.mean, frames.generated) {
        s.value(right, 40.0, TITLE, format_args!("+{extra:.0} FG   {ms:.1} ms"), TEXT);
    } else if let Some(ms) = frames.mean {
        s.value(right, 40.0, TITLE, format_args!("{ms:.1} ms"), TEXT);
    }
    pacing(s, f, right, 69.0);
    // One bar per game interval, with VINT's median threshold. Do not use
    // the interpolated 10 s graph samples to count or highlight hitches.
    let mut samples = frames.recent.clone();
    let n = samples.len();
    if n > 0 {
        let median = *samples.select_nth_unstable_by(n / 2, f32::total_cmp).1;
        let top = samples.iter().copied().fold(1000.0 / 30.0, f32::max);
        let step = inner / n as f32;
        for (i, &ms) in frames.recent.iter().enumerate() {
            let h = 38.0 * (ms / top).clamp(0.0, 1.0);
            let tone = if ms > 1.5 * median { HITCH } else { TEXT };
            s.fill(PAD + step * i as f32, 120.0 - h, (step - 0.7).max(1.0 / s.k), h, 0.0, tone);
        }
    }
    s.caption(PAD, 148.0, 16.0, "LOWS 1% / 0.1%", NAME);
    match (frames.low_1, frames.low_01) {
        (Some(one), Some(tenth)) => s.value(right, 148.0, VALUE, format_args!("{one:.0} / {tenth:.0} fps"), READING),
        _ => s.right(right, 148.0, VALUE, "-", DIM),
    };
    stutters(s, f, right, 175.0);
    s.rule(PAD, 188.0, inner, RULE);
    let m = &f.memory;
    let ratio = |used: u64, total: u64| (total > 0).then(|| 100.0 * used as f32 / total as f32);
    let pc_ram = ratio(m.ram_total.saturating_sub(m.ram_free), m.ram_total);
    let vram = ratio(m.vram, m.vram_budget);
    let meters = [
        ("GAME CPU", f.load.program, colour(mocha::SKY)),
        ("GPU", f.load.gpu, colour(mocha::MAUVE)),
        ("PC RAM", pc_ram, if m.ram_low() { BAD } else { NOW }),
        ("VRAM", vram, if m.vram_over() { BAD } else { READING }),
    ];
    for (index, (label, reading, colour)) in meters.into_iter().enumerate() {
        let x = PAD + inner * (index as f32 + 0.5) / 4.0;
        meter(s, x, label, reading, colour);
    }
    s.caption(PAD, 313.0, 17.0, "VINT", ACCENT);
    let space = if let Some((pad, low)) = f.pad.map(pad_line) {
        s.right(right, 313.0, SMALL, &pad, if low { WARN } else { DIM }) - 6.0
    } else {
        right
    };
    if let Some(label) = &frames.generation_provider {
        let start = PAD + 48.0;
        if start + s.width(SMALL, label) <= space {
            s.left(start, 313.0, SMALL, label, TEXT);
        }
    }
}

fn meter(s: &mut Sheet<'_>, x: f32, label: &str, reading: Option<f32>, colour: Paint) {
    let reading = reading.filter(|v| v.is_finite() && *v >= 0.0);
    let diameter = (62.0 * s.k).round() as u32;
    let at = (((x - 31.0) * s.k).round() as usize, (203.0 * s.k).round() as usize);
    let fraction = (reading.unwrap_or(0.0) / 100.0).min(1.0);
    s.canvas.gauge(at, diameter, fraction, colour, TRACK);
    let text = reading.map_or_else(|| "-".to_owned(), |value| format!("{value:.0}%"));
    let font = if text.len() > 4 { SMALL } else { VALUE };
    let left = x - s.width(font, &text) * 0.5;
    s.left(left, 239.0, font, &text, if reading.is_some() { TEXT } else { DIM });
    let face = Face { display: true, ..s.face((16.0, false)) };
    let width = s.ink.width(face, label);
    s.canvas.text(s.ink, face, x * s.k - width * 0.5, 286.0 * s.k, label, colour);
}

fn details(s: &mut Sheet<'_>, f: &Figures, version: &str) {
    s.rule(PAD, 328.0, INNER, RULE);
    s.caption(PAD, 351.0, 17.0, "RENDER", NAME);
    s.value(RIGHT, 351.0, BODY, format_args!("Native {version}"), DIM);
    let mut text = String::new();
    let a = &f.about;
    if a.render == a.output {
        let _ = write!(text, "{}×{}", a.output.0, a.output.1);
    } else {
        let _ = write!(text, "{}×{} to {}×{}", a.render.0, a.render.1, a.output.0, a.output.1);
    }
    s.left(PAD, 376.0, SMALL, &text, TEXT);
    s.right(RIGHT, 376.0, SMALL, &a.upscaler, TEXT);
}

fn frame_time(s: &mut Sheet<'_>, f: &Figures) {
    const TOP: f32 = 414.0;
    const TALL: f32 = 47.0;
    s.caption(PAD, 402.0, 16.0, "FRAME TIME   10 S", NAME);
    if let Some(longest) = f.frames.longest {
        s.value(RIGHT, 402.0, SMALL, format_args!("Max / {:.0} s   {longest:.1} ms", f.frames.covered), TEXT);
    }
    let x = PAD + GUTTER;
    let w = INNER - GUTTER;
    s.fill(x, TOP, w, TALL, 0.0, Paint(TEXT.0, 0.04));
    let Some(mean) = f.frames.mean else { return };
    // The guide sits at two fifths of the height: twice its time still has
    // room, a longer frame touches the top.
    let guide = guide(mean);
    let most = guide * 2.5;
    let heights: Vec<f32> = f.frames.graph.iter().map(|ms| ms / most).collect();
    let area = Area { x: (x * s.k).round(), ..s.area(x, TOP, w, TALL) };
    let thick = (1.4 * s.k).max(1.4);
    s.canvas.curve(area, &heights, thick, ACCENT, Paint(ACCENT.0, 0.30));
    let y = TOP + TALL * (1.0 - guide / most);
    s.rule(x, y, w, Paint(0xFF_FF_FF, 0.45));
    s.value(x - 6.0, y + 4.0, SMALL, format_args!("{}", Guide(guide)), TEXT);
    s.right(x - 6.0, TOP + TALL, SMALL, "ms", DIM);
}

/// A guide's label: whole unless it is a short time.
struct Guide(f32);

impl std::fmt::Display for Guide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 < 10.0 { write!(f, "{:.1}", self.0) } else { write!(f, "{:.0}", self.0) }
    }
}

fn limits(s: &mut Sheet<'_>, f: &Figures) {
    let limit = limit(f);
    let paint = if limit.problem { WARN } else { TEXT };
    s.left(PAD + 12.0, 485.0, TITLE, limit.what, paint);
    let rows = s.lines(PAD + 12.0, 505.0, INNER - 12.0, 17.0, &limit.why, DIM);
    s.fill(PAD, 473.0, 3.0, 17.0 + 17.0 * rows as f32, 0.0, if limit.problem { WARN } else { ACCENT });
}

fn loads(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 533.0, INNER, RULE);
    let l = &f.load;
    let hot = |share: Option<f32>, from: f32| share.is_some_and(|v| v >= from);
    let rows = [
        ("CPU, whole PC", l.pc, hot(l.pc, PC_FULL)),
        ("Busiest thread", l.thread, hot(l.thread, THREAD_FULL)),
    ];
    for (i, (name, share, hot)) in rows.into_iter().enumerate() {
        let y = 555.0 + 23.0 * i as f32;
        s.left(PAD, y, BODY, name, NAME);
        bar(s, PAD + 112.0, y - 7.0, INNER - 166.0, share.unwrap_or(0.0) / 100.0, if hot { WARN } else { BAR });
        match share {
            Some(v) => s.value(RIGHT, y, VALUE, format_args!("{v:.0}%"), if hot { WARN } else { TEXT }),
            None => s.right(RIGHT, y, VALUE, "-", DIM),
        };
    }
}

/// A thin bar, `share` of it filled.
fn bar(s: &mut Sheet<'_>, x: f32, y: f32, w: f32, share: f32, paint: Paint) {
    s.fill(x, y, w, 4.0, 2.0, TRACK);
    let filled = w * share.clamp(0.0, 1.0);
    if filled > 0.5 {
        s.fill(x, y, filled.max(4.0), 4.0, 2.0, paint);
    }
}

fn video_memory(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 592.0, INNER, RULE);
    let m = &f.memory;
    let over = m.vram_over();
    let ink = if over { BAD } else { TEXT };
    // The budget is what the system leaves this program, not the card's size.
    let title = match m.vram_card {
        0 => "Video memory".to_owned(),
        card => format!("Video memory ({:.0} GB card)", gib(card)),
    };
    s.left(PAD, 613.0, VALUE, &title, TEXT);
    let from = s.value(RIGHT, 613.0, BODY, format_args!(" of {:.1} GB", gib(m.vram_budget)), DIM);
    s.value(from, 613.0, VALUE, format_args!("{:.1}", gib(m.vram)), ink);

    // The segments fill the bar to the share of the budget in use.
    let (y, tall) = (625.0, 8.0);
    s.fill(PAD, y, INNER, tall, 2.0, TRACK);
    let whole = m.vram_budget.max(m.vram).max(1) as f32;
    let h = &m.held;
    let parts = [h.textures, h.buffers, h.targets, h.ray_tracing, m.other()];
    let mut at = PAD;
    for (bytes, (_, paint)) in parts.into_iter().zip(OWNERS) {
        let w = INNER * bytes as f32 / whole;
        let room = (RIGHT - at).max(0.0);
        if w > 0.0 {
            s.fill(at, y, (w - 1.0).max(0.6).min(room), tall, 1.0, paint);
        }
        at += w;
    }
    if over {
        // Where the budget ends.
        let x = PAD + INNER * m.vram_budget as f32 / whole;
        s.fill(x - 1.0, y - 3.0, 2.0, tall + 6.0, 1.0, BAD);
    }

    let free = m.vram_budget.saturating_sub(m.vram);
    let wide = [166.0, INNER - 166.0 - 18.0];
    let entries = OWNERS.into_iter().zip(parts).map(|((name, paint), bytes)| (name, Some(paint), bytes));
    for (i, (name, paint, bytes)) in entries.chain([("Free", None, free)]).enumerate() {
        // Down the left column, then the right one.
        let (column, row) = (i / 3, i % 3);
        let x = PAD + column as f32 * (wide[0] + 18.0);
        let y = 651.0 + 22.0 * row as f32;
        s.fill(x, y - 8.0, 8.0, 8.0, 2.0, paint.unwrap_or(TRACK));
        s.left(x + 14.0, y, SMALL, name, DIM);
        s.value(x + wide[column], y, (12.0, true), format_args!("{:.1}", gib(bytes)), TEXT);
    }

    let hot = m.shared_high();
    s.left(PAD, 722.0, BODY, "Shared (RAM the GPU reads)", DIM);
    s.value(RIGHT, 722.0, VALUE, format_args!("{:.1} GB", gib(m.shared)), if hot { WARN } else { TEXT });
}

fn system_memory(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 734.0, INNER, RULE);
    let m = &f.memory;
    let middle = RIGHT - 88.0;
    s.right(middle, 754.0, SMALL, "Game", DIM);
    s.right(RIGHT, 754.0, SMALL, "Left on PC", DIM);
    let rows = [
        (775.0, "RAM", m.ram, m.ram_free, m.ram_low()),
        (797.0, "RAM + page file", m.commit, m.commit_left, m.commit_low()),
    ];
    for (y, name, game, left, low) in rows {
        s.left(PAD, y, BODY, name, DIM);
        // 0: the system does not count it (Wine has no commit per program).
        match game {
            0 => s.right(middle, y, VALUE, "-", DIM),
            _ => s.value(middle, y, VALUE, format_args!("{:.1} GB", gib(game)), TEXT),
        };
        s.value(RIGHT, y, VALUE, format_args!("{:.1} GB", gib(left)), if low { BAD } else { TEXT });
    }
}

fn pipelines(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 809.0, INNER, RULE);
    let p = &f.pipelines;
    s.caption(PAD, 830.0, 16.0, "PIPELINES", NAME);
    let from = s.right(RIGHT, 830.0, BODY, " ready", DIM);
    s.value(from, 830.0, VALUE, format_args!("{}", Thousands(p.ready)), TEXT);
    s.caption(PAD, 851.0, 16.0, "COMPILING NOW", NAME);
    s.value(RIGHT, 851.0, VALUE, format_args!("{}", p.compiling), if p.compiling > 0 { ACCENT } else { TEXT });
}

/// As many whole words of `name` as `room` holds, one at least.
pub fn fitting(name: &str, room: f32, mut width: impl FnMut(&str) -> f32) -> &str {
    let mut name = name;
    while width(name) > room
        && let Some((shorter, _)) = name.rsplit_once(' ')
    {
        name = shorter;
    }
    name
}

fn parts(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 861.0, INNER, RULE);
    let p = &f.parts;
    for (i, (name, part)) in [("GPU", p.gpu.as_str()), ("CPU", p.cpu.as_str()), ("Game disk", p.disk)].into_iter().enumerate() {
        let y = 880.0 + 21.0 * i as f32;
        let end = s.left(PAD, y, SMALL, name, DIM);
        let (part, paint) = if part.is_empty() { ("-", DIM) } else { (part, TEXT) };
        let part = fitting(part, RIGHT - end - 8.0, |text| s.width(SMALL, text));
        s.right(RIGHT, y, SMALL, part, paint);
    }
}

/// `12345` as `12,345`.
pub struct Thousands(pub u64);

impl std::fmt::Display for Thousands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.0 / 1_000_000, self.0 / 1000 % 1000, self.0 % 1000) {
            (0, 0, n) => write!(f, "{n}"),
            (0, k, n) => write!(f, "{k},{n:03}"),
            (m, k, n) => write!(f, "{m},{k:03},{n:03}"),
        }
    }
}
