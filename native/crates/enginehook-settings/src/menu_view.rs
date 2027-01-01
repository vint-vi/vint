// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! What the F10 menu looks like, as shapes in units of its own (a pixel of an
//! output 1080 pixels high), and where a click goes. Built only when
//! something changed; the adapter draws the shapes with the performance
//! panel's canvas and colours. The size never changes with what is in it.

use std::borrow::Cow;

use enginehook_text::{m, t};

use crate::group::{Page, State};
use crate::knobs::KNOBS;
use crate::layout::{about_text, applies_mark, applies_text, label_text, value_text};
use crate::menu::{Action, Menu, Row, Tab};
use crate::model::{Applies, Field, Settings};
use crate::words::shown;

/// The menu at scale 1.
pub const WIDTH: f32 = 1000.0;
pub const HEIGHT: f32 = 760.0;
/// The most of the output it may take, each way.
const MOST: f32 = 0.94;

const PAD: f32 = 20.0;
const RIGHT: f32 = WIDTH - PAD;
const HEAD: f32 = 52.0;
/// The scrolled rows.
const LIST_TOP: f32 = 62.0;
pub const LIST_H: i32 = 546;
const LIST_END: f32 = LIST_TOP + LIST_H as f32;
/// The list of places on the left of a tab that has groups.
const SIDE_W: f32 = 158.0;
const SIDE_STEP: f32 = 30.0;
/// The columns of a row from its right end: the value, then when it applies.
const ROW_RIGHT: f32 = RIGHT - 14.0;
const VALUE_W: f32 = 262.0;
const VALUE_X: f32 = ROW_RIGHT - 8.0 - VALUE_W;
const MARK_X: f32 = VALUE_X - 112.0;
const RESET_X: f32 = MARK_X - 72.0;
const ARROW: f32 = 30.0;
/// The words about the focused row.
const DETAIL_TOP: f32 = LIST_END + 10.0;
const DETAIL_H: f32 = 98.0;

/// The one line at the top of the Advanced page, in English: the launcher's
/// until its texts are in the language files too. The menu shows
/// [`warning_text`].
pub const WARNING: &str = "Experimental: these can crash the game, break the picture or slow it down. Change one at a time.";

/// The one line at the top of the Advanced page.
pub fn warning_text() -> &'static str {
    t::F10_WARNING.get()
}

/// A box in the menu's units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Area {
        Area { x, y, w, h }
    }

    pub fn holds(self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// A colour by what it is for; the drawing side has the values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Tab,
    ActiveTab,
    OnPaper,
    Ground,
    Rule,
    /// A control, and one under the mouse.
    Raised,
    Field,
    Rail,
    SwitchOn,
    SwitchOff,
    Knob,
    Over,
    /// The focused row.
    Focus,
    Thumb,
    Text,
    Dim,
    /// What cannot be changed.
    Off,
    Accent,
    /// A chosen control's ground.
    Chosen,
    Warn,
    WarnGround,
    /// The marks of when a setting applies: at once, after a pause.
    Now,
    Pause,
    /// The ground of a small plate over the game's picture ([`crate::hud`]).
    Plate,
    /// Something is going wrong, or is being recorded.
    Bad,
}

/// Sizes of letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Font {
    Small,
    Body,
    Strong,
    Title,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Fill { area: Area, radius: f32, tone: Tone },
    /// One line from, around or up to `x`, its baseline at `y`, at most `most`
    /// wide.
    Text { x: f32, y: f32, align: Align, most: f32, font: Font, tone: Tone, text: Cow<'static, str> },
    /// What follows shows only between these heights; `None`: everywhere.
    Clip(Option<(f32, f32)>),
}

/// What is at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// The menu itself, and nothing on it.
    Ground,
    Close,
    Tab(Tab),
    /// A place of [`Menu::jumps`].
    Jump(usize),
    Row(usize),
    /// The arrows of a row's value.
    Less(usize),
    More(usize),
    /// A changed row back to its default.
    Reset(usize),
    /// One of a row's values shown side by side.
    Choice(usize, usize),
    ScrollBar,
}

/// The menu as shapes from the back to the front, and its places likewise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub shapes: Vec<Shape>,
    pub places: Vec<(Area, Hit)>,
    clip: Option<(f32, f32)>,
}

impl Scene {
    /// What is at a place of the menu.
    pub fn at(&self, place: (f32, f32)) -> Option<Hit> {
        self.places.iter().rev().find(|(area, _)| area.holds(place)).map(|(_, hit)| *hit)
    }

    fn fill(&mut self, area: Area, radius: f32, tone: Tone) {
        self.shapes.push(Shape::Fill { area, radius, tone });
    }

    fn text(&mut self, x: f32, y: f32, most: f32, (font, tone): (Font, Tone), text: impl Into<Cow<'static, str>>) {
        self.shapes.push(Shape::Text { x, y, align: Align::Left, most, font, tone, text: text.into() });
    }

    /// One line in the middle of `area`.
    fn label(&mut self, area: Area, (font, tone): (Font, Tone), text: impl Into<Cow<'static, str>>) {
        let (x, y) = (area.x + area.w / 2.0, area.y + area.h / 2.0 + 5.0);
        self.shapes.push(Shape::Text { x, y, align: Align::Centre, most: area.w - 8.0, font, tone, text: text.into() });
    }

    fn ending(&mut self, x: f32, y: f32, most: f32, (font, tone): (Font, Tone), text: impl Into<Cow<'static, str>>) {
        self.shapes.push(Shape::Text { x, y, align: Align::Right, most, font, tone, text: text.into() });
    }

    fn clip(&mut self, clip: Option<(f32, f32)>) {
        self.clip = clip;
        self.shapes.push(Shape::Clip(clip));
    }

    fn place(&mut self, area: Area, hit: Hit) {
        let (top, end) = self.clip.unwrap_or((0.0, HEIGHT));
        let (from, to) = (area.y.max(top), (area.y + area.h).min(end));
        if from < to {
            self.places.push((Area { y: from, h: to - from, ..area }, hit));
        }
    }

    /// A control of its own that can be pressed.
    fn control(&mut self, view: &MenuView<'_>, area: Area, chosen: bool, hit: Hit, text: &'static str) {
        let over = view.menu.hover == Some(hit);
        if matches!(hit, Hit::Tab(_)) {
            self.fill(area, 0.0, if chosen { Tone::ActiveTab } else { Tone::Tab });
            let tone = if chosen { Tone::OnPaper } else if over { Tone::Accent } else { Tone::Text };
            self.label(area, (Font::Title, tone), text);
            self.place(area, hit);
            return;
        }
        let ground = if chosen { Tone::SwitchOn } else if over { Tone::Over } else { Tone::Field };
        self.fill(Area { x: area.x + 1., w: area.w - 2., ..area }, 0., ground);
        let tone = if chosen { Tone::OnPaper } else { Tone::Text };
        self.label(area, (if chosen { Font::Strong } else { Font::Body }, tone), text);
        self.place(area, hit);
    }

    /// A dot and a word: when a change applies.
    fn mark(&mut self, x: f32, y: f32, most: f32, applies: Applies, text: &'static str) {
        let tone = match applies {
            Applies::Now => Tone::Now,
            Applies::TitleReset => Tone::Pause,
            Applies::NextLaunch | Applies::NotWired => Tone::Warn,
        };
        self.fill(Area::new(x, y - 8.0, 7.0, 7.0), 3.5, tone);
        self.text(x + 13.0, y, most - 13.0, (Font::Small, Tone::Dim), text);
    }
}

/// What the menu shows.
pub struct MenuView<'a> {
    pub menu: &'a Menu,
    pub settings: &'a Settings,
    /// The title's live values, by knob index, when read.
    pub live: Option<&'a [u32]>,
    /// Its own ones, read before this run first asked for others.
    pub own: Option<&'a [u32]>,
    /// Why this PC's graphics card cannot do a member.
    pub unavailable: &'a [Option<&'static str>],
    /// A line for the user (file error, request answer).
    pub status: Option<&'a str>,
}

impl MenuView<'_> {
    /// The label of the raw value `values` holds for member `index`.
    fn held(values: Option<&[u32]>, index: usize) -> Option<&'static str> {
        let (bits, knob) = values?.get(index).copied().zip(KNOBS.get(index))?;
        // Not in this version of the title, or a number no choice names.
        if knob.span().is_none() || knob.kind.count() == 0 {
            return None;
        }
        Some(knob.kind.label_of_bits(bits).map_or(t::F10_VALUE_ANOTHER.get(), |label| shown(plain(label))))
    }

    fn state(field: Field) -> State {
        match field {
            Field::Title(index) => KNOBS.get(index).map_or(State::Works, |k| k.state),
            _ => State::Works,
        }
    }

    /// Why the row cannot be used here, although the title has it.
    fn refused(&self, field: Field) -> Option<&'static str> {
        match field {
            Field::Title(index) => self.unavailable.get(index).copied().flatten(),
            Field::RenderScale | Field::Fsr4Model if !self.settings.upscaler.uses_render_scale() => {
                Some(t::F10_ONLY_WITH_FSR4.get())
            }
            Field::AntiLag => crate::model::no_anti_lag(),
            Field::FirstPersonFov if !self.settings.first_person => Some(t::F10_ONLY_WITH_FIRST_PERSON.get()),
            _ => None,
        }
    }
}

/// A choice's label without its note: `1 (default)` is `1`.
fn plain(label: &'static str) -> &'static str {
    label.strip_suffix(" (default)").unwrap_or(label)
}

/// Where the menu is in an output.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Placed {
    pub scale: f32,
    pub output: (u32, u32),
    /// Its top left corner and size, in pixels.
    pub at: (u32, u32),
    pub size: (usize, usize),
}

impl Placed {
    /// In the middle of `output`, as large as the larger of its height and the
    /// monitor's Windows scaling (1.0 = 100 %) asks, times the user's text
    /// size, and never past the output.
    pub fn new(output: (u32, u32), windows: f32, size: f32) -> Placed {
        let (w, h) = (output.0 as f32, output.1 as f32);
        let wanted = (h / 1080.0).max(windows) * size;
        let scale = wanted.min(h * MOST / HEIGHT).min(w * MOST / WIDTH).max(0.1);
        let size = ((WIDTH * scale).round() as usize, (HEIGHT * scale).round() as usize);
        let at = |whole: u32, own: usize| whole.saturating_sub(own as u32) / 2;
        Placed { scale, output, at: (at(output.0, size.0), at(output.1, size.1)), size }
    }

    /// The menu's place at a share of the output's width and height.
    pub fn from_share(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let to = |share: f32, whole: u32, at: u32| (share * whole as f32 - at as f32) / self.scale.max(0.1);
        (to(x, self.output.0, self.at.0), to(y, self.output.1, self.at.1))
    }
}

/// The second line of a row: why it is not an ordinary one.
fn second_line(field: Field) -> Option<&'static str> {
    let Field::Title(index) = field else { return None };
    let knob = KNOBS.get(index)?;
    knob.state.why().or(knob.advanced.map(enginehook_text::Text::get))
}

/// Whether a row shows all its values side by side.
const fn side_by_side(field: Field) -> bool {
    matches!(field, Field::Profile | Field::Preset)
}

fn height(row: Row) -> i32 {
    match row {
        Row::Warning => 52,
        Row::Heading(_) => 38,
        Row::Button(_) => 40,
        Row::Set(field) if side_by_side(field) => 62,
        Row::Set(field) if second_line(field).is_some() => 52,
        Row::Set(_) => 36,
    }
}

/// How far down row `at` starts in the whole list.
pub fn top_of(rows: &[Row], at: usize) -> i32 {
    rows.iter().take(at).map(|row| height(*row)).sum()
}

/// How far the list can be scrolled.
pub fn most_scroll(rows: &[Row]) -> i32 {
    (top_of(rows, rows.len()) - LIST_H).max(0)
}

/// The scroll bar's thumb: its top and height.
fn thumb(menu: &Menu) -> Option<(f32, f32)> {
    let most = most_scroll(&menu.rows);
    if most == 0 {
        return None;
    }
    let shown = LIST_H as f32;
    let tall = (shown * shown / (most as f32 + shown)).max(36.0);
    Some((LIST_TOP + (shown - tall) * menu.scroll as f32 / most as f32, tall))
}

/// How far to scroll for the thumb's middle to be at height `y`.
pub fn scroll_at(menu: &Menu, y: f32) -> i32 {
    let Some((_, tall)) = thumb(menu) else { return 0 };
    let share = (y - LIST_TOP - tall / 2.0) / (LIST_H as f32 - tall);
    (share * most_scroll(&menu.rows) as f32).round() as i32
}

/// Builds the menu into `s`, in the memory of the last one.
pub fn build(view: &MenuView<'_>, s: &mut Scene) {
    s.shapes.clear();
    s.places.clear();
    s.clip = None;
    let whole = Area::new(0.0, 0.0, WIDTH, HEIGHT);
    s.fill(whole, 0.0, Tone::Ground);
    s.place(whole, Hit::Ground);
    head(view, s);
    let left = if view.menu.tab.has_groups() {
        places(view, s);
        PAD + SIDE_W + 14.0
    } else {
        PAD
    };
    rows(view, s, left);
    detail(view, s);
    keys(view, s);
}

fn head(view: &MenuView<'_>, s: &mut Scene) {
    s.text(PAD + 4.0, 32.0, 120.0, (Font::Title, Tone::Accent), "VINT");
    let mut x = PAD + SIDE_W + 14.0;
    for tab in Tab::ALL {
        let area = Area::new(x, 11.0, 100.0, 31.0);
        s.control(view, area, tab == view.menu.tab, Hit::Tab(tab), tab.label());
        x += 106.0;
    }
    s.control(view, Area::new(RIGHT - 70.0, 11.0, 70.0, 31.0), false, Hit::Close, t::F10_CLOSE.get());
    s.fill(Area::new(PAD, HEAD, RIGHT - PAD, 1.0), 0.0, Tone::Rule);
}

/// The places on the left; the one the focus is in is marked.
fn places(view: &MenuView<'_>, s: &mut Scene) {
    let here = view.menu.jumps().map(|(at, _)| at).filter(|at| *at <= view.menu.row).last();
    s.fill(Area::new(PAD, LIST_TOP, SIDE_W, LIST_H as f32), 0., Tone::Rail);
    for (i, (at, name)) in view.menu.jumps().enumerate() {
        let area = Area::new(PAD, LIST_TOP + i as f32 * SIDE_STEP, SIDE_W, SIDE_STEP - 3.0);
        let (chosen, over) = (here == Some(at), view.menu.hover == Some(Hit::Jump(at)));
        if chosen || over {
            s.fill(area, 0., if chosen { Tone::Chosen } else { Tone::Over });
            if chosen {
                s.fill(Area { w: 3., ..area }, 0., Tone::Accent);
            }
        }
        let tone = if chosen { Tone::Accent } else if over { Tone::Text } else { Tone::Dim };
        s.text(area.x + 12.0, area.y + 18.5, SIDE_W - 16.0, (if chosen { Font::Strong } else { Font::Body }, tone), name);
        s.place(area, Hit::Jump(at));
    }
}

fn rows(view: &MenuView<'_>, s: &mut Scene, left: f32) {
    let menu = view.menu;
    s.clip(Some((LIST_TOP, LIST_END)));
    let mut y = LIST_TOP - menu.scroll as f32;
    for (i, &row) in menu.rows.iter().enumerate() {
        let tall = height(row) as f32;
        let area = Area::new(left, y, ROW_RIGHT - left, tall);
        y += tall;
        if area.y >= LIST_END || y <= LIST_TOP {
            continue;
        }
        if row.stops() {
            s.place(area, Hit::Row(i));
        }
        if i == menu.row {
            s.fill(Area { h: tall - 2.0, y: area.y + 1.0, ..area }, 0.0, Tone::Focus);
        }
        match row {
            Row::Warning => warning(s, area),
            Row::Heading(group) => {
                s.text(left + 12.0, area.y + 26.0, 300.0, (Font::Title, Tone::Accent), group.label());
                s.fill(Area::new(left + 12.0, area.y + 34.0, area.w - 20.0, 1.0), 0.0, Tone::Rule);
            }
            Row::Button(action) => button(view, s, area, i, action),
            Row::Set(field) if side_by_side(field) => choices(view, s, area, i, field),
            Row::Set(field) => setting(view, s, area, i, field),
        }
    }
    note(view, s, left, y);
    s.clip(None);
    if let Some((top, tall)) = thumb(menu) {
        s.place(Area::new(RIGHT - 12.0, LIST_TOP, 14.0, LIST_H as f32), Hit::ScrollBar);
        let tone = if menu.hover == Some(Hit::ScrollBar) { Tone::Dim } else { Tone::Thumb };
        s.fill(Area::new(RIGHT - 7.0, top, 6.0, tall), 0., tone);
    }
}

fn warning(s: &mut Scene, area: Area) {
    let sign = Area::new(area.x + 4.0, area.y + 4.0, area.w - 8.0, area.h - 12.0);
    s.fill(sign, 0., Tone::WarnGround);
    s.text(sign.x + 14.0, sign.y + 25.0, 16.0, (Font::Title, Tone::Warn), "!");
    s.text(sign.x + 30.0, sign.y + 25.0, sign.w - 40.0, (Font::Body, Tone::Warn), warning_text());
}

/// The name of a button that is no setting and what it does, here and in the
/// launcher.
pub fn action_text(action: Action) -> (&'static str, &'static str) {
    let (name, about) = match action {
        Action::GiveBack => (t::F10_GIVE_BACK, t::F10_GIVE_BACK_ABOUT),
        Action::ResetAdvanced => (t::F10_RESET_ADVANCED, t::F10_RESET_ADVANCED_ABOUT),
        Action::Unsupported => (t::F10_UNSUPPORTED, t::F10_UNSUPPORTED_ABOUT),
    };
    (name.get(), about.get())
}

/// How many settings the title does not support.
pub fn unsupported_count() -> usize {
    KNOBS.iter().filter(|k| Page::of(k) == Page::Unsupported).count()
}

fn button(view: &MenuView<'_>, s: &mut Scene, area: Area, i: usize, action: Action) {
    let menu = view.menu;
    let (name, _) = action_text(action);
    if action == Action::Unsupported {
        s.text(area.x + 12.0, area.y + 25.0, 280.0, (Font::Strong, Tone::Text), m::f10_unsupported_count(unsupported_count()));
        let what = if menu.unsupported { t::F10_HIDE.get() } else { t::F10_SHOW.get() };
        s.ending(ROW_RIGHT - 12.0, area.y + 25.0, 80.0, (Font::Body, Tone::Accent), what);
        return;
    }
    let sure = menu.sure && menu.row == i;
    let (text, tone) = if sure { (t::F10_PRESS_AGAIN.get(), Tone::Warn) } else { (name, Tone::Text) };
    let area = Area::new(area.x + 10.0, area.y + 5.0, 290.0, 30.0);
    s.fill(area, 0., if sure { Tone::WarnGround } else { Tone::Field });
    s.label(area, (Font::Body, tone), text);
}

/// A row with all its values side by side, and its state under them.
fn choices(view: &MenuView<'_>, s: &mut Scene, area: Area, i: usize, field: Field) {
    let refused = view.refused(field);
    let usable = refused.is_none();
    let label = if usable { Tone::Text } else { Tone::Off };
    s.text(area.x + 12.0, area.y + 25.0, 150.0, (Font::Strong, label), label_text(field));
    let now = value_text(view.settings, field);
    let all = view.settings.choices(field);
    let (from, end) = (area.x + 170.0, ROW_RIGHT - 8.0);
    let y = area.y + 51.0;
    if let Some(why) = refused {
        s.text(from, area.y + 25.0, end - from, (Font::Body, Tone::Off), why);
        return;
    }
    let step = (end - from) / all.len().max(1) as f32;
    let mut custom = true;
    for (n, choice) in all.iter().enumerate() {
        let part = Area::new(from + n as f32 * step, area.y + 6.0, step, 28.0);
        let name = value_text(choice, field);
        custom &= name != now;
        s.control(view, part, name == now, Hit::Choice(i, n), name);
    }
    let note = if field == Field::Profile { t::F10_PROFILE_NOTE.get() } else { t::F10_PRESET_NOTE.get() };
    s.text(from, y, 256.0, (Font::Small, Tone::Dim), note);
    match field.applies() {
        Applies::Now => {}
        Applies::TitleReset => s.mark(from + 268.0, y, 160.0, Applies::TitleReset, t::F10_MARK_PART_PAUSE.get()),
        later => s.mark(from + 268.0, y, 160.0, later, t::F10_MARK_PART_NEXT_START.get()),
    }
    if custom {
        s.ending(end - 4.0, y, 150.0, (Font::Small, Tone::Accent), m::f10_now_is(now));
    }
}

fn setting(view: &MenuView<'_>, s: &mut Scene, area: Area, i: usize, field: Field) {
    let state = MenuView::state(field);
    let refused = view.refused(field);
    let usable = state.adjustable() && refused.is_none();
    let ink = if usable || matches!(state, State::Elsewhere(..)) { Tone::Text } else { Tone::Off };
    let left = area.x + 12.0;
    s.text(left, area.y + 23.0, RESET_X - left - 4.0, (Font::Body, ink), label_text(field));
    let value = Area::new(VALUE_X, area.y + (area.h - 28.0) / 2.0, VALUE_W, 28.0);
    if let Some(why) = second_line(field) {
        let risky = matches!(state, State::Works);
        let (x, tone) = if risky { (left + 11.0, Tone::Warn) } else { (left, Tone::Off) };
        if risky {
            s.text(left, area.y + 41.0, 10.0, (Font::Strong, Tone::Warn), "!");
        }
        s.text(x, area.y + 41.0, RESET_X - x - 4.0, (Font::Small, tone), why);
    }
    let middle = value.y + 19.0;
    match state {
        State::Works => {}
        State::Elsewhere(to, _) => {
            s.fill(value, 0., Tone::Field);
            s.label(value, (Font::Body, Tone::Accent), m::f10_go_to(label_text(to)));
            return;
        }
        State::NoEffect(_) | State::Locked(_) => {
            let Field::Title(index) = field else { return };
            let now = MenuView::held(view.live, index).or(MenuView::held(view.own, index));
            s.label(value, (Font::Body, Tone::Off), now.unwrap_or(t::COMMON_DEFAULT.get()));
            let mark = if matches!(state, State::Locked(_)) { t::F10_MARK_LOCKED.get() } else { t::F10_MARK_NO_EFFECT.get() };
            s.text(MARK_X, middle, 100.0, (Font::Small, Tone::Off), mark);
            return;
        }
    }
    if usable {
        s.mark(MARK_X, middle, 104.0, field.applies(), applies_mark(field.applies()));
    } else {
        s.text(MARK_X, middle, 100.0, (Font::Small, Tone::Off), t::F10_MARK_NOT_AVAILABLE.get());
    }
    if usable && view.settings.changed(field) {
        s.fill(Area::new(left - 9.0, area.y + 15.0, 5.0, 5.0), 2.5, Tone::Accent);
        let (part, hit) = (Area::new(RESET_X, value.y + 3.0, 56.0, 22.0), Hit::Reset(i));
        let over = view.menu.hover == Some(hit);
        s.fill(part, 0., if over { Tone::Over } else { Tone::Field });
        s.label(part, (Font::Small, Tone::Accent), t::F10_RESET.get());
        s.place(part, hit);
    }
    let mut own = false;
    let mut text = Cow::Borrowed(value_text(view.settings, field));
    if let Field::Title(index) = field {
        own = view.settings.title[index].is_none();
        if let Some(live) = MenuView::held(view.live, index).filter(|_| own) {
            text = m::f10_default_is(live).into();
        }
    }
    let ink = if !usable { Tone::Off } else if own { Tone::Dim } else { Tone::Text };
    // Only true two-state fields get a switch. A title boolean also has
    // "Game default", so it must keep its three-way stepper.
    let on = match field {
        Field::Effect(effect) => Some(view.settings.effects.on(effect)),
        Field::FirstPerson => Some(view.settings.first_person),
        Field::Subtitles => Some(view.settings.subtitles),
        Field::AntiLag => Some(view.settings.anti_lag),
        _ => None,
    };
    if let Some(on) = on {
        let hit = Hit::More(i);
        let track = Area::new(value.x + value.w - 48., value.y + 3., 44., 22.);
        if usable && view.menu.hover == Some(hit) {
            s.fill(value, 0., Tone::Over);
        }
        s.ending(track.x - 12., middle, value.w - 64., (Font::Strong, ink), text);
        s.fill(track, 0., if !usable { Tone::Raised } else if on { Tone::SwitchOn } else { Tone::SwitchOff });
        let thumb = Area::new(track.x + if on { 25. } else { 3. }, track.y + 3., 16., 16.);
        s.fill(thumb, 0., if !usable { Tone::Off } else if on { Tone::OnPaper } else { Tone::Knob });
        if usable {
            s.place(value, hit);
        }
        return;
    }

    s.fill(value, 0., Tone::Field);
    let inner = Area::new(value.x + ARROW, value.y, value.w - 2.0 * ARROW, value.h);
    s.label(inner, (if own { Font::Body } else { Font::Strong }, ink), text);
    for (x, hit, direction) in [(value.x, Hit::Less(i), -1.), (value.x + value.w - ARROW, Hit::More(i), 1.)] {
        let part = Area::new(x, value.y, ARROW, value.h);
        let over = usable && view.menu.hover == Some(hit);
        s.fill(part, 0., if over { Tone::SwitchOn } else { Tone::Raised });
        let ink = if !usable { Tone::Off } else if over { Tone::OnPaper } else { Tone::Accent };
        // A geometric chevron remains legible with every fallback font.
        for d in -5i32..=5 {
            let dx = direction * (2.5 - d.abs() as f32);
            s.fill(Area::new(x + ARROW / 2. + dx - 1.5, part.y + 13.5 + d as f32, 3., 1.), 0., ink);
        }
        if usable {
            s.place(part, hit);
        }
    }
}

/// What a whole tab has to say, under its rows.
fn note(view: &MenuView<'_>, s: &mut Scene, left: f32, y: f32) {
    let text: Cow<'static, str> = match view.menu.tab {
        // From what to what the image is scaled; follows the rows.
        Tab::Display => view.settings.scaling_shown().into(),
        // Written into every settings set the title applies; its own profile
        // save then keeps them.
        Tab::Game => t::F10_NOTE_GAME.get().into(),
        Tab::Graphics | Tab::Advanced | Tab::Overlay => return,
    };
    s.text(left + 12.0, y + 26.0, ROW_RIGHT - left - 24.0, (Font::Body, Tone::Dim), text);
}

/// The focused row in words: what it is, what it holds, when it applies.
fn detail(view: &MenuView<'_>, s: &mut Scene) {
    let card = Area::new(PAD, DETAIL_TOP, RIGHT - PAD, DETAIL_H);
    s.fill(card, 0., Tone::Rail);
    s.fill(Area { w: 3., ..card }, 0., Tone::Accent);
    let (x, wide) = (card.x + 14.0, card.w - 28.0);
    let field = match view.menu.focused() {
        Some(Row::Set(field)) => field,
        Some(Row::Button(action)) => {
            let (name, about) = action_text(action);
            s.text(x, card.y + 27.0, wide, (Font::Title, Tone::Text), name);
            s.text(x, card.y + 52.0, wide, (Font::Body, Tone::Dim), about);
            return;
        }
        _ => return,
    };
    s.text(x, card.y + 27.0, 320.0, (Font::Title, Tone::Text), label_text(field));
    s.text(x, card.y + 52.0, wide - 260.0, (Font::Body, Tone::Text), about_text(view.settings, field));
    let end = card.x + card.w - 14.0;
    if let Field::Title(index) = field {
        if let Some(section) = KNOBS[index].section() {
            s.ending(end, card.y + 52.0, 250.0, (Font::Small, Tone::Dim), m::f10_in_game_code(section.label()));
        }
        // Only what has a value to name in this version of the title.
        if KNOBS[index].span().is_some() && KNOBS[index].kind.count() != 0 {
            let known = |values| MenuView::held(values, index).unwrap_or(t::F10_VALUE_NOT_READ.get());
            s.ending(end - 220.0, card.y + 27.0, 200.0, (Font::Body, Tone::Dim), m::f10_now_is(known(view.live)));
            s.ending(end, card.y + 27.0, 210.0, (Font::Body, Tone::Dim), m::f10_default_is(known(view.own)));
        }
    }
    let y = card.y + 80.0;
    let state = MenuView::state(field);
    if let Some(why) = view.refused(field).or(state.why()) {
        let tone = if matches!(state, State::Elsewhere(..)) { Tone::Dim } else { Tone::Warn };
        s.text(x, y, wide, (Font::Body, tone), why);
        return;
    }
    s.mark(x, y, 420.0, field.applies(), applies_text(field));
    if let Some(risk) = second_line(field) {
        s.ending(end, y, 470.0, (Font::Body, Tone::Warn), m::f10_risk_is(risk));
    }
}

/// A key and what it does. The line is laid out from the letters' widths
/// ([`key_width`]): the words differ in length from language to language.
type Hint = (enginehook_text::Text, enginehook_text::Text);

const KEYS: [Hint; 6] = [
    (t::F10_KEY_UP_DOWN, t::F10_DOES_CHOOSE),
    (t::F10_KEY_LEFT_RIGHT, t::F10_DOES_CHANGE),
    (t::F10_KEY_DEL, t::F10_DOES_DEFAULT),
    (t::F10_KEY_TAB, t::F10_DOES_NEXT_PAGE),
    (t::F10_KEY_SHIFT_UP_DOWN, t::F10_DOES_NEXT_GROUP),
    (t::F10_KEY_ESC, t::F10_DOES_CLOSE),
];
const PAD_KEYS: [Hint; 6] = [
    (t::F10_PAD_DPAD, t::F10_DOES_CHOOSE_CHANGE),
    (t::F10_PAD_A, t::F10_DOES_PRESS),
    (t::F10_PAD_X, t::F10_DOES_DEFAULT),
    (t::F10_PAD_SHOULDERS, t::F10_DOES_PAGE),
    (t::F10_PAD_TRIGGERS, t::F10_DOES_GROUP),
    (t::F10_PAD_B, t::F10_DOES_CLOSE),
];

/// The room a hint's words take at the small size, from how wide its letters
/// are: about 6.2 units for a narrow one, 12.5 for a wide one of Chinese,
/// Japanese or Korean. The drawing side cuts what is still too long.
fn key_width(text: &str) -> f32 {
    text.chars().map(|c| if u32::from(c) >= 0x1100 { 12.5 } else { 6.2 }).sum::<f32>() + 4.0
}

/// Select one controller family for the help strip, using the same
/// preference and active pad as the title. The offline menu follows input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hints {
    Keyboard,
    Xbox,
    PlayStation,
}

static HINTS: std::sync::OnceLock<fn(bool) -> Hints> = std::sync::OnceLock::new();

pub fn set_hints(select: fn(bool) -> Hints) {
    let _ = HINTS.set(select);
}

/// The family whose keys are named now. `by_pad`: a pad was used last.
pub(crate) fn hints(by_pad: bool) -> Hints {
    HINTS.get().map_or(if by_pad { Hints::Xbox } else { Hints::Keyboard }, |pick| pick(by_pad))
}

pub(crate) fn pad_label(key: &str, hints: Hints) -> &str {
    match key.split_once(',') {
        Some((_, sony)) if hints == Hints::PlayStation => sony.trim(),
        Some((xbox, _)) => xbox.trim(),
        None => key,
    }
}

#[test]
fn pad_hints_use_just_one_family_and_keep_the_translated_direction_pad() {
    assert_eq!(pad_label("A, Cross", Hints::PlayStation), "Cross");
    assert_eq!(pad_label("LB RB, L1 R1", Hints::Xbox), "LB RB");
    assert_eq!(pad_label("D-pad", Hints::PlayStation), "D-pad");
}

fn keys(view: &MenuView<'_>, s: &mut Scene) {
    let y = HEIGHT - 17.0;
    // A message takes the line: what went wrong, or what is waited for.
    if let Some(status) = view.status {
        s.text(PAD + 4.0, y, RIGHT - PAD - 8.0, (Font::Body, Tone::Warn), status.to_owned());
        return;
    }
    let mut x = PAD + 4.0;
    let hints = hints(view.menu.by_pad);
    let pad = hints != Hints::Keyboard;
    for (key, what) in if pad { PAD_KEYS } else { KEYS } {
        let key = if pad { pad_label(key.get(), hints) } else { key.get() };
        let what = what.get();
        let (wide, room) = (key_width(key), key_width(what));
        s.fill(Area::new(x - 3., y - 15., wide + 5., 20.), 0., Tone::Field);
        s.text(x, y, wide, (Font::Small, Tone::Accent), key);
        s.text(x + wide + 5.0, y, room, (Font::Small, Tone::Dim), what);
        x += wide + room + 14.0;
    }
    if !pad {
        s.ending(RIGHT - 4.0, y, (RIGHT - 4.0 - x).max(0.0), (Font::Small, Tone::Dim), t::F10_SAVED_ON_CLOSING.get());
    }
}
