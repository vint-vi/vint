//! A page as data: what is drawn, and where a click or the keyboard can go.
//! The pages build it from the state, the window draws it and asks it what is
//! under the pointer. The looks of the controls, with their hover, pressed,
//! focus and disabled states, are all here.

use enginehook_host::config::file::Folder;
use windows_sys::Win32::UI::WindowsAndMessaging::HICON;

use super::canvas::{Canvas, Fit, Font, Rect};
use super::palette::{self as p, Colour};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Play,
    Settings,
}

/// Everything a player can press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    Tab(Page),
    /// From the Play page's summary to the settings.
    ToSettings,
    /// The edit field of the game folder.
    GamePath,
    Pick(Folder),
    /// The folder's default again.
    Unset(Folder),
    OpenConfig,
    OpenLogs,
    OpenData,
    OpenLog,
    /// Takes the message at the top away.
    Dismiss,
    Play,
    /// The two answers to graphics nobody tested; [`Id::Dismiss`] is the third.
    StartAnyway,
    PlayDefaults,
    Benchmark,
    /// The benchmark's result: its text to the clipboard, its file.
    CopyResult,
    OpenResult,
    /// The preparation alone.
    Prepare,
    /// Asks before it empties the driver's cache; then the two answers.
    CleanCache,
    CleanNow,
    KeepCache,
    /// While it prepares.
    Stop,
    Skip,
    /// Asks before it deletes; then the two answers.
    OldShaders,
    DeleteOld,
    KeepOld,
    OpenSettings,
    ReplaceSettings,
    Group(usize),
    Row(usize),
    Less(usize),
    More(usize),
    /// The row back to its default.
    Reset(usize),
    /// A button of the F10 menu's lists, by its row.
    Deed(usize),
    /// Scrolls to a heading, by its row.
    Topic(usize),
    /// The search field, and what empties it.
    Find,
    ClearFind,
    /// An entry of the open list.
    Choice(usize),
    ScrollBar,
    /// The first start's guide: on, back, and away with it.
    Next,
    Back,
    SkipGuide,
    /// The launcher's own list of folders: a folder of it, the folder above,
    /// "this one", and away with it.
    Entry(usize),
    BrowseUp,
    BrowseTake,
    BrowseCancel,
}

/// What the player's hands are on, by what was used last. It changes at any
/// moment and decides only what is shown: the focus ring, the hints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Input {
    #[default]
    Mouse,
    Keys,
    Pad(Family),
}

/// Whose button pictures a pad gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    /// Letters in rings.
    Letters,
    /// The four shapes.
    Shapes,
}

/// A direction of the arrow keys, the pad's cross or its stick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    Up,
    Down,
    Left,
    Right,
}

/// What a hint shows before its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sign {
    Accept,
    Back,
    Third,
    Fourth,
    /// Both shoulder buttons.
    Shoulders,
    View,
    /// Up and down, left and right.
    Move,
    Sideways,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Target {
    pub id: Id,
    pub area: Rect,
    /// The part of `area` that shows.
    pub shown: Rect,
    pub enabled: bool,
    /// The Tab key stops here.
    pub stop: bool,
}

pub(super) enum Shape {
    Fill { area: Rect, radius: i32, colour: Colour },
    Frame { area: Rect, radius: i32, width: i32, colour: Colour },
    Text { area: Rect, text: String, font: Font, fit: Fit, colour: Colour },
    /// A ring inside the box, bright at `head` (degrees clockwise from the top)
    /// and fading out behind it.
    Arc { area: Rect, width: i32, head: i32, colour: Colour },
    Clip(Option<Rect>),
    Icon(Rect),
    /// A box at part `alpha` of 256 of its colour.
    Shade { area: Rect, radius: i32, colour: Colour, alpha: u32 },
    /// A stroke between two places, in tenths of a unit.
    Line { from: (i32, i32), to: (i32, i32), width: i32, colour: Colour },
}

/// What the pointer and the keyboard are at.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Hot {
    pub hover: Option<Id>,
    pub pressed: Option<Id>,
    /// Shown only once the keyboard or a pad was used; the search field always.
    pub focus: Option<Id>,
    pub input: Input,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Button {
    Plain,
    /// The one that starts the game.
    Main,
    /// A selected entry of a list or a tab.
    Chosen,
    /// Text alone until the pointer is on it.
    Quiet,
    /// The large Play, with its shadow.
    Hero,
}

pub(super) const BODY: Font = Font { size: 13, bold: false };
pub(super) const SMALL: Font = Font { size: 12, bold: false };
pub(super) const STRONG: Font = Font { size: 14, bold: true };
pub(super) const TITLE: Font = Font { size: 18, bold: true };
/// The page's name, and the state in large words on the Play page.
pub(super) const HEAD: Font = Font { size: 26, bold: true };
/// VINT, 2026-12-30. Segoe UI headings can measure 110 physical pixels at 288 DPI.
pub(super) const HEAD_HEIGHT: i32 = 38;

#[derive(Default)]
pub(super) struct Scene {
    pub shapes: Vec<Shape>,
    pub targets: Vec<Target>,
    pub hot: Hot,
    clip: Option<Rect>,
    /// Where the edit field of the game folder goes.
    pub edit: Option<Rect>,
    /// The scrolled list: its view and the height of what is in it.
    pub list: Option<(Rect, i32)>,
    /// How far a wait's animation is, in frames; `None`: nothing moves, a
    /// still sign stands in its place.
    pub phase: Option<u32>,
    /// What changes from one frame to the next.
    pub moving: Vec<Rect>,
}

/// How far the spinner's arc turns in a frame, in degrees: once round in about a second.
const TURN: u32 = 12;

fn mark_of(area: Rect) -> Rect {
    Rect::new(area.x, area.y + (area.h - 18) / 2, 18, 18)
}

impl Scene {
    pub fn new(hot: Hot) -> Self {
        Scene { hot, ..Scene::default() }
    }

    pub fn clip(&mut self, area: Option<Rect>) {
        self.clip = area;
        self.shapes.push(Shape::Clip(area));
    }

    pub fn fill(&mut self, area: Rect, radius: i32, colour: Colour) {
        self.shapes.push(Shape::Fill { area, radius, colour });
    }

    pub fn frame(&mut self, area: Rect, radius: i32, width: i32, colour: Colour) {
        self.shapes.push(Shape::Frame { area, radius, width, colour });
    }

    pub fn card(&mut self, area: Rect) {
        self.fill(area, 8, p::PANEL);
    }

    pub fn shade(&mut self, area: Rect, radius: i32, colour: Colour, alpha: u32) {
        self.shapes.push(Shape::Shade { area, radius, colour, alpha });
    }

    /// A stroke between two places given in tenths of a unit.
    pub fn line(&mut self, from: (i32, i32), to: (i32, i32), width: i32, colour: Colour) {
        self.shapes.push(Shape::Line { from, to, width, colour });
    }

    pub fn input(&self) -> Input {
        self.hot.input
    }

    pub fn text(&mut self, area: Rect, text: impl Into<String>, font: Font, fit: Fit, colour: Colour) {
        self.shapes.push(Shape::Text { area, text: text.into(), font, fit, colour });
    }

    /// A state in words, with a mark of its own so that the colour is not
    /// all that tells it: a tick, or an exclamation mark.
    pub fn state(&mut self, area: Rect, text: &str, colour: Colour) {
        let mark = mark_of(area);
        self.frame(mark, 9, 1, colour);
        let sign = if colour == p::GOOD { "\u{2713}" } else if colour == p::DIM { "\u{2026}" } else { "!" };
        self.text(mark, sign, Font { size: 12, bold: true }, Fit::Centre, colour);
        self.text(Rect::new(area.x + 26, area.y, area.w - 26, area.h), text, STRONG, Fit::Left, colour);
    }

    /// [`Scene::state`] for a wait: a spinner is its mark while it can move.
    pub fn waiting(&mut self, area: Rect, text: &str, colour: Colour) {
        let Some(phase) = self.phase else { return self.state(area, text, colour) };
        self.spinner(mark_of(area), phase);
        self.text(Rect::new(area.x + 26, area.y, area.w - 26, area.h), text, STRONG, Fit::Left, colour);
    }

    /// An arc that goes round in an 18 unit box, its tail fading out.
    pub fn spinner(&mut self, mark: Rect, phase: u32) {
        let head = (phase % (360 / TURN) * TURN) as i32;
        self.shapes.push(Shape::Arc { area: mark.inset(1), width: 2, head, colour: p::ACCENT });
        self.moving.push(mark);
    }

    pub fn target(&mut self, id: Id, area: Rect, enabled: bool, stop: bool) {
        let shown = self.clip.map_or(area, |c| {
            let (x, y) = (area.x.max(c.x), area.y.max(c.y));
            Rect::new(x, y, area.right().min(c.right()) - x, area.bottom().min(c.bottom()) - y)
        });
        self.targets.push(Target { id, area, shown, enabled, stop });
    }

    pub fn is_hover(&self, id: Id) -> bool {
        self.hot.hover == Some(id)
    }

    fn is_pressed(&self, id: Id) -> bool {
        self.hot.pressed == Some(id) && self.is_hover(id)
    }

    /// The ring of the control the keyboard is at.
    pub fn ring(&mut self, id: Id, area: Rect, radius: i32) {
        if self.hot.focus == Some(id) {
            self.frame(area.inset(-3), radius + 3, 2, p::ACCENT);
        }
    }

    pub fn button(&mut self, id: Id, area: Rect, label: &str, look: Button, enabled: bool, stop: bool) {
        let (hover, pressed) = (enabled && self.is_hover(id), enabled && self.is_pressed(id));
        let pick = |rest, over, down| if pressed { down } else if hover { over } else { rest };
        let (ground, ink) = match look {
            _ if !enabled && look != Button::Quiet => (Some(p::RAISED_PRESSED), p::OFF),
            Button::Main | Button::Hero => (Some(pick(p::ACCENT, p::ACCENT_HOVER, p::ACCENT_PRESSED)), p::ON_ACCENT),
            Button::Plain => (Some(pick(p::RAISED, p::RAISED_HOVER, p::RAISED_PRESSED)), p::TEXT),
            Button::Chosen => (Some(p::RAISED), p::ACCENT),
            Button::Quiet => {
                let over = (hover || pressed).then(|| pick(p::RAISED, p::RAISED, p::RAISED_PRESSED));
                (over, if enabled { p::TEXT } else { p::OFF })
            }
        };
        let round = if look == Button::Hero { 12 } else { 6 };
        if look == Button::Hero && enabled {
            // Depth: a soft shadow under it, nearer while it is pressed.
            let drop = if pressed { 2 } else { 6 };
            for (grow, alpha) in [(10, 28), (6, 44), (2, 72)] {
                self.shade(Rect::new(area.x - grow, area.y - grow + drop, area.w + 2 * grow, area.h + 2 * grow), round + grow, p::SHADOW, alpha);
            }
        }
        if let Some(ground) = ground {
            self.fill(area, round, ground);
        }
        if look == Button::Hero && enabled {
            // A lighter upper edge: the button stands out of the page.
            self.shade(Rect::new(area.x + 2, area.y + 2, area.w - 4, area.h / 2 - 2), round - 2, p::TEXT, 26);
        }
        if !enabled && matches!(look, Button::Main | Button::Hero) {
            self.frame(area, round, 1, p::LINE);
        }
        let font = match look {
            Button::Hero => HEAD,
            Button::Main => TITLE,
            Button::Chosen => STRONG,
            _ => BODY,
        };
        match id {
            // Names in a column start at one place.
            Id::Group(_) | Id::Tab(_) | Id::Entry(_) | Id::BrowseUp => {
                if look == Button::Chosen {
                    self.fill(Rect::new(area.x, area.y + 8, 3, area.h - 16), 1, p::ACCENT);
                }
                // A folder's name can be of any length: it is shortened in its middle.
                let fit = if matches!(id, Id::Entry(_)) { Fit::Path } else { Fit::Left };
                self.text(Rect::new(area.x + 16, area.y, area.w - 20, area.h), label, font, fit, ink);
            }
            Id::Reset(_) | Id::Topic(_) => self.text(area, label, SMALL, Fit::Centre, ink),
            Id::Less(_) | Id::More(_) => self.text(area, label, TITLE, Fit::Centre, ink),
            _ => self.text(area, label, font, Fit::Centre, ink),
        }
        self.target(id, area, enabled, stop);
        self.ring(id, area, round);
    }

    /// An on/off switch: the knob's side and the word say the state.
    pub fn switch(&mut self, id: Id, area: Rect, on: bool, enabled: bool) {
        let hover = enabled && self.is_hover(id);
        let body = Rect::new(area.right() - 44, area.y + (area.h - 24) / 2, 44, 24);
        let knob = Rect::new(if on { body.right() - 21 } else { body.x + 3 }, body.y + 3, 18, 18);
        if on && enabled {
            self.fill(body, 12, if hover { p::ACCENT_HOVER } else { p::ACCENT });
            self.fill(knob, 9, p::ON_ACCENT);
        } else {
            self.fill(body, 12, if hover { p::RAISED_HOVER } else { p::RAISED });
            self.frame(body, 12, 1, if hover { p::THUMB_HOVER } else { p::LINE });
            self.fill(knob, 9, if enabled { p::DIM } else { p::LINE });
        }
        let word = Rect::new(area.x, area.y, area.w - 54, area.h);
        self.text(word, if on { "On" } else { "Off" }, BODY, Fit::Right, if enabled { p::TEXT } else { p::OFF });
        self.target(id, area, enabled, false);
    }

    /// The topmost control at a place.
    pub fn at(&self, x: i32, y: i32) -> Option<Target> {
        self.targets.iter().rev().find(|t| t.shown.holds(x, y)).copied()
    }

    pub fn find(&self, id: Id) -> Option<Target> {
        self.targets.iter().find(|t| t.id == id).copied()
    }

    /// The control the Tab key goes to from `now`.
    pub fn next_stop(&self, now: Option<Id>, forward: bool) -> Option<Id> {
        self.next_of(now, forward, |_| true)
    }

    /// The next control among those `kind` takes, round the ends.
    pub fn next_of(&self, now: Option<Id>, forward: bool, kind: impl Fn(Id) -> bool) -> Option<Id> {
        let stops: Vec<Id> = self.targets.iter().filter(|t| t.stop && t.enabled && kind(t.id)).map(|t| t.id).collect();
        let count = stops.len();
        if count == 0 {
            return None;
        }
        let next = match (stops.iter().position(|id| Some(*id) == now), forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        Some(stops[next])
    }

    /// The control the arrow keys or a pad go to from `now`: the nearest one
    /// that lies that way, among those `kind` takes.
    pub fn toward(&self, now: Id, way: Way, kind: impl Fn(Id) -> bool) -> Option<Id> {
        let from = self.find(now).map(|t| if t.shown.w > 0 && t.shown.h > 0 { t.shown } else { t.area })?;
        let span = |r: Rect| match way {
            Way::Up | Way::Down => (r.x, r.right(), r.y, r.bottom()),
            Way::Left | Way::Right => (r.y, r.bottom(), r.x, r.right()),
        };
        let (a0, a1, b0, b1) = span(from);
        let forward = matches!(way, Way::Down | Way::Right);
        let mut best: Option<(i32, Id)> = None;
        for t in self.targets.iter().filter(|t| t.stop && t.enabled && t.id != now && t.shown.w > 0 && t.shown.h > 0 && kind(t.id)) {
            let (c0, c1, d0, d1) = span(t.shown);
            // It starts where this one ends, give or take a frame's width.
            let gap = if forward { d0 - b1 } else { b0 - d1 };
            if gap < -4 {
                continue;
            }
            let aside = (c0 - a1).max(a0 - c1).max(0);
            // Beside counts three times: a neighbour in line wins over a nearer one askew.
            let cost = gap.max(0) + 3 * aside + ((c0 + c1) - (a0 + a1)).abs() / 16;
            if best.is_none_or(|(least, _)| cost < least) {
                best = Some((cost, t.id));
            }
        }
        best.map(|(_, id)| id)
    }

    pub fn draw(&self, canvas: &mut Canvas, whole: Rect, icon: HICON) {
        canvas.clip(None);
        canvas.fill(whole, 0, p::GROUND);
        for shape in &self.shapes {
            match shape {
                Shape::Text { area, .. } if canvas.outside(*area) => {}
                Shape::Fill { area, radius, colour } => canvas.fill(*area, *radius, *colour),
                Shape::Frame { area, radius, width, colour } => canvas.frame(*area, *radius, *width, *colour),
                Shape::Text { area, text, font, fit, colour } => canvas.text(*area, text, *font, *fit, *colour),
                Shape::Arc { area, width, head, colour } => canvas.arc(*area, *width, *head, *colour),
                Shape::Clip(area) => canvas.clip(*area),
                Shape::Icon(area) if !icon.is_null() => canvas.icon(*area, icon),
                Shape::Icon(_) => {}
                Shape::Shade { area, radius, colour, alpha } => canvas.shade(*area, *radius, *colour, *alpha as f32 / 256.0),
                Shape::Line { from, to, width, colour } => {
                    let unit = |v: (i32, i32)| (v.0 as f32 / 10.0, v.1 as f32 / 10.0);
                    canvas.line(unit(*from), unit(*to), *width as f32 / 10.0, *colour);
                }
            }
        }
        canvas.clip(None);
    }
}
