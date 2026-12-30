//! The window's frame around the pages: the rail on the left with Play and
//! the themes of the settings, the page beside it, the bar of hints at the
//! bottom. The frame is laid out in units of 1/96 inch for any size between
//! [`Frame::SMALLEST`] and [`Frame::LARGEST`]; a larger window has larger units
//! ([`fitted`]), as a game's interface has.
//!
//! A new page is a [`Page`], a line in [`entries`] and its builder in
//! [`animated`]; the other pages are not touched.

use super::app::App;
use super::browse::{self, Browse};
use super::canvas::{Fit, Font, Rect};
use super::guide::{self, Step};
use super::hints;
use super::options::groups;
use super::page_prepare::{self, Preparing};
use super::palette as p;
use super::scene::{Button, Hot, Id, Input, Page, Scene, Shape, Sign};
use super::words;
use super::{page_play, page_settings};

/// The rail's width, the bar's height and the pages' margin.
pub(super) const RAIL: i32 = 232;
pub(super) const BAR: i32 = 44;
pub(super) const EDGE: i32 = 28;
/// The widest a page's own column gets; a wider window has it in the middle.
const COLUMN: i32 = 1140;

/// The client area in units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub w: i32,
    pub h: i32,
}

impl Frame {
    pub const SMALLEST: Frame = Frame { w: 1040, h: 680 };
    /// Past this the units grow instead of the room.
    pub const LARGEST: Frame = Frame { w: 1400, h: 900 };

    /// Where a page is built.
    pub fn page(self) -> Rect {
        let room = self.w - RAIL - 2 * EDGE;
        let w = room.min(COLUMN);
        Rect::new(RAIL + EDGE + (room - w) / 2, 22, w, self.h - BAR - 22 - 16)
    }
}

/// The scale to draw at and the frame it gives, for a client area of
/// `client` pixels on a monitor of `dpi`: the monitor's own scale while the
/// window is between the smallest and the largest frame, less in a smaller
/// window (a low screen), more in a larger one (full screen on a television).
pub(super) fn fitted(dpi: u32, client: (i32, i32)) -> (u32, Frame) {
    let (small, large) = (Frame::SMALLEST, Frame::LARGEST);
    let units = |pixels: i32, dpi: u32| (i64::from(pixels) * 96 / i64::from(dpi.max(1))) as i32;
    let (w, h) = (units(client.0, dpi), units(client.1, dpi));
    // Parts of 1024.
    let part = |have: i32, of: i32| i64::from(have) * 1024 / i64::from(of);
    let scale = if w < small.w || h < small.h {
        part(w, small.w).min(part(h, small.h))
    } else if w > large.w && h > large.h {
        part(w, large.w).min(part(h, large.h))
    } else {
        1024
    };
    let drawn = ((i64::from(dpi) * scale / 1024) as u32).max(48);
    (drawn, Frame { w: units(client.0, drawn).max(small.w), h: units(client.1, drawn).max(small.h) })
}

/// The open list of a row's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Open {
    pub row: usize,
    /// The entry the pointer or the keyboard is at.
    pub at: usize,
}

/// What the window shows of the state.
pub(super) struct View<'a> {
    pub frame: Frame,
    pub page: Page,
    pub group: usize,
    pub scroll: i32,
    pub open: Option<Open>,
    /// The row that waits for a key.
    pub waits: Option<usize>,
    /// What is searched; empty: the group shows.
    pub find: String,
    /// The settings the title does nothing with are shown.
    pub unsupported: bool,
    /// The button that asks for a second press.
    pub sure: Option<usize>,
    /// The step of the first start's guide, while it leads.
    pub guide: Option<Step>,
    /// The launcher's own list of folders, while it is open.
    pub browse: Option<&'a Browse>,
    pub hot: Hot,
}

/// A page with nothing moving.
#[cfg(test)]
pub(super) fn build(app: &App, view: &View<'_>) -> Scene {
    animated(app, view, None)
}

/// One line of the rail.
pub(super) enum Entry {
    /// A page of its own, above the settings.
    Page(Page, &'static str),
    /// The name of what follows.
    Heading(&'static str),
    Search,
    /// A theme of the settings, by its group.
    Group(usize, &'static str),
}

/// The rail from top to bottom: the pages, then the settings by theme.
pub(super) fn entries() -> Vec<Entry> {
    let mut all = vec![Entry::Page(Page::Play, words::rail_play()), Entry::Heading(words::rail_settings()), Entry::Search];
    all.extend(groups(false).iter().enumerate().map(|(i, group)| Entry::Group(i, group.name)));
    all
}

const TITLE: Font = Font { size: 19, bold: true };
const LABEL: Font = Font { size: 11, bold: true };

fn head(s: &mut Scene, frame: Frame) {
    s.fill(Rect::new(0, 0, RAIL, frame.h), 0, p::RAIL);
    s.fill(Rect::new(RAIL, 0, 1, frame.h), 0, p::RAISED);
    s.shapes.push(Shape::Icon(Rect::new(20, 20, 32, 32)));
    s.text(Rect::new(62, 18, RAIL - 70, 36), words::program_name(), TITLE, Fit::Left, p::TEXT);
}

/// The rail's entries. They scroll by themselves when the window is too low
/// for all of them: the chosen one is always in sight.
fn rail(app: &App, view: &View<'_>, s: &mut Scene) {
    let entries = entries();
    let height = |entry: &Entry| match entry {
        Entry::Page(..) => 44,
        Entry::Heading(_) => 40,
        Entry::Search | Entry::Group(..) => 38,
    };
    let finds = !view.find.trim().is_empty();
    let chosen = |entry: &Entry| match entry {
        Entry::Page(page, _) => *page == view.page,
        Entry::Group(group, _) => view.page == Page::Settings && *group == view.group && !finds,
        _ => false,
    };
    let area = Rect::new(0, 72, RAIL, view.frame.h - 72 - 12);
    let total: i32 = entries.iter().map(height).sum();
    let above: i32 = entries.iter().take_while(|e| !chosen(e)).map(height).sum();
    let scroll = (above + 22 - area.h / 2).clamp(0, (total - area.h).max(0));
    s.clip(Some(area));
    let mut y = area.y - scroll;
    for entry in &entries {
        let row = Rect::new(12, y + 2, RAIL - 24, height(entry) - 4);
        let look = if chosen(entry) { Button::Chosen } else { Button::Quiet };
        match entry {
            Entry::Page(page, name) => s.button(Id::Tab(*page), row, name, look, true, true),
            Entry::Heading(name) => s.text(Rect::new(28, y + 16, RAIL - 40, 18), *name, LABEL, Fit::Left, p::OFF),
            Entry::Search => page_settings::search(view, s, row),
            Entry::Group(group, name) => s.button(Id::Group(*group), row, name, look, app.config.is_ok(), true),
        }
        y += height(entry);
    }
    s.clip(None);
}

/// What the buttons do where the focus is.
fn hints_of(app: &App, view: &View<'_>, s: &Scene) -> Vec<(Sign, &'static str)> {
    let mut out = Vec::new();
    let focus = view.hot.focus;
    let pad = matches!(view.hot.input, Input::Pad(_));
    if app.preparing.is_some() {
        out.push((Sign::Accept, words::hint_choose()));
    } else if view.open.is_some() {
        out.extend([(Sign::Move, words::hint_move()), (Sign::Accept, words::hint_choose()), (Sign::Back, words::hint_close())]);
    } else if view.waits.is_some() {
        out.push((Sign::Back, words::hint_leave()));
    } else if view.browse.is_some() {
        out.extend([(Sign::Accept, words::hint_open()), (Sign::Third, words::hint_take_folder()), (Sign::Back, words::hint_up())]);
    } else {
        match focus {
            Some(Id::Row(row)) => {
                let item = page_settings::listed(app, view.group, &view.find, view.unsupported).and_then(|g| g.items.get(row).copied());
                if let Some(item) = item {
                    out.extend(page_settings::hints(app, item));
                }
                out.push((Sign::Back, words::hint_themes()));
            }
            Some(Id::Tab(_) | Id::Group(_)) => out.extend([(Sign::Move, words::hint_move()), (Sign::Accept, words::hint_open())]),
            Some(id) if s.find(id).is_some() => {
                out.extend([(Sign::Move, words::hint_move()), (Sign::Accept, words::hint_choose())]);
                if view.guide.is_some() || view.page == Page::Settings {
                    out.push((Sign::Back, words::hint_back()));
                }
            }
            _ => out.push((Sign::Move, words::hint_move())),
        }
        if view.guide.is_none() && pad {
            out.push((Sign::Shoulders, words::hint_theme()));
        }
    }
    out.push((Sign::View, words::hint_full_screen()));
    out
}

/// A page at a frame of its waits' animation ([`Scene::phase`]).
pub(super) fn animated(app: &App, view: &View<'_>, phase: Option<u32>) -> Scene {
    let mut s = Scene::new(view.hot);
    s.phase = phase;
    let frame = view.frame;
    let page = frame.page();
    head(&mut s, frame);
    if let Some(step) = view.guide {
        guide::rail(step, app, &mut s, frame);
    } else if app.preparing.is_none() && view.browse.is_none() {
        // Nothing can be changed under a preparation, and the list of folders
        // is left by its own buttons: no way to another page.
        rail(app, view, &mut s);
    }
    if let Some(browse) = view.browse.filter(|_| app.preparing.is_none()) {
        browse::build(browse, &mut s, page);
    } else if let Some(step) = view.guide {
        guide::build(step, app, &mut s, page);
    } else if let Some(session) = &app.preparing {
        let at = session.at();
        let view = Preparing { at: at.as_ref(), stopping: session.stopping(), skipped: session.skipped() };
        page_prepare::build(&view, &mut s, page);
    } else {
        match view.page {
            Page::Play => page_play::build(app, &mut s, page),
            Page::Settings => page_settings::build(app, view, &mut s, page),
        }
    }
    let hints = hints_of(app, view, &s);
    hints::bar(&mut s, Rect::new(RAIL + 1, frame.h - BAR, frame.w - RAIL - 1, BAR), &hints);
    s
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
