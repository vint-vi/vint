//! The panel's layout: [`Figures`] to a picture. Sizes are written for an
//! output 1080 pixels high and scaled as one ([`scale`]).

use std::fmt::Write as _;

use super::canvas::{Area, Canvas, Face, Ink, Paint};
use super::figures::{Figures, PC_FULL, THREAD_FULL, gib, limit, pad_line};

/// The panel at scale 1. The height never changes with the figures.
pub const WIDTH: f32 = 316.0;
pub const HEIGHT: f32 = 766.0;
/// The most of the output's height the panel may take.
const MOST: f32 = 0.86;

const PAD: f32 = 16.0;
const RIGHT: f32 = WIDTH - PAD;
const INNER: f32 = WIDTH - 2.0 * PAD;

/// The panel's colours and letters, also the settings menu's.
pub const GROUND: Paint = Paint(0x12_15_1A, 0.86);
pub const EDGE: Paint = Paint(0xFF_FF_FF, 0.10);
pub const RULE: Paint = Paint(0xFF_FF_FF, 0.10);
pub const TRACK: Paint = Paint(0xFF_FF_FF, 0.13);
pub const TEXT: Paint = Paint(0xF2_F4_F8, 1.0);
pub const DIM: Paint = Paint(0xB4_BC_C9, 1.0);
const BAR: Paint = Paint(0xD9_DE_E8, 1.0);
pub const ACCENT: Paint = Paint(0xA3_AF_FF, 1.0);
/// Something is wrong; and what makes it wrong right now.
pub const WARN: Paint = Paint(0xFF_A9_4D, 1.0);
pub const BAD: Paint = Paint(0xFF_7B_70, 1.0);

/// The card's memory by owner: told apart by lightness as well as by hue,
/// none near the warning colours.
const OWNERS: [(&str, Paint); 5] = [
    ("Textures", Paint(0xA3_AF_FF, 1.0)),
    ("Geometry, buffers", Paint(0x5B_C8_C0, 1.0)),
    ("Written by the GPU", Paint(0x4A_86_E8, 1.0)),
    ("Ray tracing", Paint(0xC9_E6_E4, 1.0)),
    ("Other", Paint(0x84_8D_9C, 1.0)),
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
const HUGE: (f32, bool) = (50.0, true);

impl Sheet<'_> {
    fn face(&self, (size, strong): (f32, bool)) -> Face {
        Face { px: (size * self.k).round().max(1.0) as u16, strong }
    }

    fn width(&mut self, font: (f32, bool), text: &str) -> f32 {
        let face = self.face(font);
        self.ink.width(face, text) / self.k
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
    let (width, height) = extent(scale);
    canvas.start(width, height);
    let mut s = Sheet { canvas, ink, k: scale, text: String::new() };
    s.fill(0.0, 0.0, WIDTH, HEIGHT, 8.0, EDGE);
    let hair = 1.0 / scale * scale.floor().max(1.0);
    s.fill(hair, hair, WIDTH - 2.0 * hair, HEIGHT - 2.0 * hair, 8.0 - hair, GROUND);
    head(&mut s, f, version);
    frame_time(&mut s, f);
    limits(&mut s, f);
    loads(&mut s, f);
    video_memory(&mut s, f);
    system_memory(&mut s, f);
    pipelines(&mut s, f);
    parts(&mut s, f);
}

fn head(s: &mut Sheet<'_>, f: &Figures, version: &str) {
    s.left(PAD, 27.0, VALUE, "EngineHook", ACCENT);
    s.right(RIGHT, 27.0, SMALL, version, DIM);
    let rate = f.frames.mean.filter(|ms| *ms > 0.0).map(|ms| 1000.0 / ms);
    let mut text = String::new();
    match rate {
        Some(fps) => {
            let _ = write!(text, "{fps:.0}");
        }
        None => text.push('-'),
    }
    let end = s.left(PAD - 2.0, 75.0, HUGE, &text, TEXT);
    s.left(end + 8.0, 75.0, TITLE, "FPS", DIM);
    if let Some((pad, low)) = f.pad.map(pad_line) {
        s.right(RIGHT, 75.0, SMALL, &pad, if low { WARN } else { DIM });
    }
    text.clear();
    let a = &f.about;
    if a.render == a.output {
        let _ = write!(text, "{}×{}", a.output.0, a.output.1);
    } else {
        let _ = write!(text, "{}×{} to {}×{}", a.render.0, a.render.1, a.output.0, a.output.1);
    }
    s.left(PAD, 98.0, BODY, &text, TEXT);
    s.right(RIGHT, 98.0, BODY, &a.upscaler, TEXT);
}

fn frame_time(s: &mut Sheet<'_>, f: &Figures) {
    const TOP: f32 = 138.0;
    const TALL: f32 = 60.0;
    let after = s.left(PAD, 127.0, BODY, "Frame time", DIM);
    s.left(after + 6.0, 127.0, SMALL, "last 10 s", Paint(DIM.0, 0.7));
    let x = PAD + GUTTER;
    let w = INNER - GUTTER;
    s.fill(x, TOP, w, TALL, 0.0, Paint(0xFF_FF_FF, 0.04));
    let Some(mean) = f.frames.mean else {
        s.right(RIGHT, 127.0, VALUE, "- ms", TEXT);
        return lows(s, f);
    };
    s.value(RIGHT, 127.0, VALUE, format_args!("{mean:.1} ms"), TEXT);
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
    lows(s, f);
}

/// A guide's label: whole unless it is a short time.
struct Guide(f32);

impl std::fmt::Display for Guide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0 < 10.0 { write!(f, "{:.1}", self.0) } else { write!(f, "{:.0}", self.0) }
    }
}

fn lows(s: &mut Sheet<'_>, f: &Figures) {
    let columns = [PAD, PAD + 78.0, PAD + 166.0];
    let mut text = String::new();
    for (x, name, rate) in [(columns[0], "1% low", f.frames.low_1), (columns[1], "0.1% low", f.frames.low_01)] {
        s.left(x, 217.0, SMALL, name, DIM);
        text.clear();
        match rate {
            Some(fps) => {
                let _ = write!(text, "{fps:.0}");
            }
            None => text.push('-'),
        }
        s.left(x, 235.0, TITLE, &text, TEXT);
    }
    text.clear();
    if f.frames.covered >= 59.0 {
        text.push_str("Longest, last min");
    } else {
        let _ = write!(text, "Longest, last {:.0} s", f.frames.covered);
    }
    s.left(columns[2], 217.0, SMALL, &text, DIM);
    text.clear();
    match f.frames.longest {
        Some(ms) => {
            let _ = write!(text, "{ms:.1} ms");
        }
        None => text.push('-'),
    }
    s.left(columns[2], 235.0, TITLE, &text, TEXT);
}

fn limits(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 251.0, INNER, RULE);
    let limit = limit(f);
    let paint = if limit.problem { WARN } else { TEXT };
    s.left(PAD + 12.0, 276.0, TITLE, limit.what, paint);
    let rows = s.lines(PAD + 12.0, 293.0, INNER - 12.0, 16.0, &limit.why, DIM);
    s.fill(PAD, 264.0, 3.0, 17.0 + 15.0 * rows as f32, 1.5, if limit.problem { WARN } else { ACCENT });
}

fn loads(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 325.0, INNER, RULE);
    let l = &f.load;
    let hot = |share: Option<f32>, from: f32| share.is_some_and(|v| v >= from);
    let rows = [
        ("GPU", l.gpu, false),
        ("CPU, this game", l.program, false),
        ("CPU, whole PC", l.pc, hot(l.pc, PC_FULL)),
        ("Busiest thread", l.thread, hot(l.thread, THREAD_FULL)),
    ];
    for (i, (name, share, hot)) in rows.into_iter().enumerate() {
        let y = 347.0 + 21.0 * i as f32;
        s.left(PAD, y, BODY, name, DIM);
        bar(s, PAD + 112.0, y - 7.0, 124.0, share.unwrap_or(0.0) / 100.0, if hot { WARN } else { BAR });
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
    s.rule(PAD, 426.0, INNER, RULE);
    let m = &f.memory;
    let over = m.vram_over();
    let ink = if over { BAD } else { TEXT };
    // The budget is what the system leaves this program, not the card's size.
    let title = match m.vram_card {
        0 => "Video memory".to_owned(),
        card => format!("Video memory ({:.0} GB card)", gib(card)),
    };
    s.left(PAD, 448.0, VALUE, &title, TEXT);
    let from = s.value(RIGHT, 448.0, BODY, format_args!(" of {:.1} GB", gib(m.vram_budget)), DIM);
    s.value(from, 448.0, VALUE, format_args!("{:.1}", gib(m.vram)), ink);

    // The segments fill the bar to the share of the budget in use.
    let (y, tall) = (458.0, 8.0);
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
    let wide = [150.0, INNER - 150.0 - 18.0];
    let entries = OWNERS.into_iter().zip(parts).map(|((name, paint), bytes)| (name, Some(paint), bytes));
    for (i, (name, paint, bytes)) in entries.chain([("Free", None, free)]).enumerate() {
        // Down the left column, then the right one.
        let (column, row) = (i / 3, i % 3);
        let x = PAD + column as f32 * (wide[0] + 18.0);
        let y = 485.0 + 19.0 * row as f32;
        s.fill(x, y - 8.0, 8.0, 8.0, 2.0, paint.unwrap_or(TRACK));
        s.left(x + 14.0, y, SMALL, name, DIM);
        s.value(x + wide[column], y, (12.0, true), format_args!("{:.1}", gib(bytes)), TEXT);
    }

    let hot = m.shared_high();
    s.left(PAD, 549.0, BODY, "Shared (RAM the GPU reads)", DIM);
    s.value(RIGHT, 549.0, VALUE, format_args!("{:.1} GB", gib(m.shared)), if hot { WARN } else { TEXT });
}

fn system_memory(s: &mut Sheet<'_>, f: &Figures) {
    s.rule(PAD, 564.0, INNER, RULE);
    let m = &f.memory;
    let middle = RIGHT - 88.0;
    s.right(middle, 584.0, SMALL, "Game", DIM);
    s.right(RIGHT, 584.0, SMALL, "Left on PC", DIM);
    let rows = [
        (605.0, "RAM", m.ram, m.ram_free, m.ram_low()),
        (626.0, "RAM + page file", m.commit, m.commit_left, m.commit_low()),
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
    s.rule(PAD, 642.0, INNER, RULE);
    let p = &f.pipelines;
    s.left(PAD, 664.0, BODY, "Pipelines", DIM);
    let from = s.right(RIGHT, 664.0, BODY, " ready", DIM);
    s.value(from, 664.0, VALUE, format_args!("{}", Thousands(p.ready)), TEXT);
    s.left(PAD, 685.0, BODY, "Compiling now", DIM);
    s.value(RIGHT, 685.0, VALUE, format_args!("{}", p.compiling), if p.compiling > 0 { ACCENT } else { TEXT });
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
    s.rule(PAD, 700.0, INNER, RULE);
    let p = &f.parts;
    for (i, (name, part)) in [("GPU", p.gpu.as_str()), ("CPU", p.cpu.as_str()), ("Game disk", p.disk)].into_iter().enumerate() {
        let y = 719.0 + 17.0 * i as f32;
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
