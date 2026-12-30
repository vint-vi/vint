//! The F10 menu's state: which tab and row has the focus, how far a long tab
//! is scrolled, and what a key does to the settings. What it looks like, and
//! where the mouse is in it, is [`crate::menu_view`].

use crate::group::{Group, Page, State};
use crate::input::Key;
use crate::knobs::KNOBS;
use crate::menu_view::{self, Hit};
use crate::model::{Field, Settings};

/// The menu's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// The title's graphics settings that are safe to change.
    Graphics,
    /// The risky ones, and what the title does not support.
    Advanced,
    /// Frame cap, present mode, resolution, upscaler.
    Display,
    /// The performance overlay, its corner and size, and the menu's text size.
    Overlay,
    /// The title's language and subtitles (they prevail over a save's profile),
    /// and the first person view.
    Game,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Graphics, Tab::Advanced, Tab::Display, Tab::Overlay, Tab::Game];

    pub fn label(self) -> &'static str {
        use enginehook_text::t;
        match self {
            Tab::Graphics => t::F10_TAB_GRAPHICS.get(),
            Tab::Advanced => t::F10_TAB_ADVANCED.get(),
            Tab::Display => t::F10_TAB_DISPLAY.get(),
            Tab::Overlay => t::F10_TAB_OVERLAY.get(),
            Tab::Game => t::F10_TAB_GAME.get(),
        }
    }

    /// The port's own rows of a tab, in order (the title's settings follow
    /// their table, [`crate::knobs::KNOBS`]). A new setting is one [`Field`]
    /// here plus its model, file and layout arms.
    pub const fn own_rows(self) -> &'static [Field] {
        match self {
            Tab::Graphics => &[Field::Profile, Field::Preset, Field::TextureDetail],
            Tab::Advanced => &[],
            Tab::Display => &[
                Field::FpsCap,
                Field::Present,
                Field::Internal,
                Field::Upscaler,
                Field::RenderScale,
                Field::Fsr4Model,
                Field::AntiLag,
            ],
            Tab::Overlay => &[Field::PerfOverlay, Field::OverlayCorner, Field::CounterSize, Field::OverlayScale, Field::InterfaceLanguage],
            Tab::Game => &[Field::Language, Field::Subtitles, Field::FirstPerson, Field::FirstPersonFov],
        }
    }

    /// The rows of the tab; `open`: with those the title does not support.
    pub fn rows(self, open: bool) -> Vec<Row> {
        let mut rows = Vec::with_capacity(KNOBS.len() + Group::ALL.len());
        if self == Tab::Advanced {
            rows.push(Row::Warning);
        }
        rows.extend(self.own_rows().iter().map(|&field| Row::Set(field)));
        match self {
            Tab::Graphics => {
                rows.push(Row::Button(Action::GiveBack));
                grouped(Page::Graphics, &mut rows);
                rows.push(Row::Heading(Group::ScreenEffects));
                rows.extend(crate::effects::Effect::ALL.map(|effect| Row::Set(Field::Effect(effect))));
            }
            Tab::Advanced => {
                let risky = rows.len();
                grouped(Page::Advanced, &mut rows);
                if rows.len() > risky {
                    rows.insert(risky, Row::Button(Action::ResetAdvanced));
                }
                rows.push(Row::Button(Action::Unsupported));
                if open {
                    grouped(Page::Unsupported, &mut rows);
                }
            }
            Tab::Display | Tab::Overlay | Tab::Game => {}
        }
        rows
    }

    /// Whether the groups are listed beside the rows.
    pub const fn has_groups(self) -> bool {
        matches!(self, Tab::Graphics | Tab::Advanced)
    }

    /// The tab a field is on.
    pub fn of(field: Field) -> Tab {
        match field {
            Field::Title(index) => match KNOBS.get(index).map(Page::of) {
                None | Some(Page::Graphics) => Tab::Graphics,
                Some(Page::Advanced | Page::Unsupported) => Tab::Advanced,
            },
            _ => Tab::ALL.into_iter().find(|tab| tab.own_rows().contains(&field)).unwrap_or(Tab::Graphics),
        }
    }
}

/// The settings of `page` under their headings, in table order within one.
fn grouped(page: Page, rows: &mut Vec<Row>) {
    for group in Group::ALL {
        let mut members = members(page, group).peekable();
        if members.peek().is_some() {
            rows.push(Row::Heading(group));
            rows.extend(members.map(|index| Row::Set(Field::Title(index))));
        }
    }
}

/// The settings of `page` in `group`, by [`KNOBS`] index.
pub fn members(page: Page, group: Group) -> impl Iterator<Item = usize> {
    KNOBS.iter().enumerate().filter(move |(_, k)| k.group == group && Page::of(k) == page).map(|(index, _)| index)
}

/// What a button row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Every title setting back to the title; asks once more.
    GiveBack,
    /// The risky ones back to the title; asks once more.
    ResetAdvanced,
    /// Opens or closes the list of what the title does not support.
    Unsupported,
}

/// One line of a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The Advanced page's warning.
    Warning,
    Heading(Group),
    Set(Field),
    Button(Action),
}

impl Row {
    /// Whether the focus stops here.
    pub const fn stops(self) -> bool {
        matches!(self, Row::Set(_) | Row::Button(_))
    }
}

/// What a key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Nothing changed in the settings.
    None,
    /// A field changed.
    Changed(Field),
    /// The menu opened.
    Opened,
    /// The menu closed; `dirty` when a setting changed while it was open.
    Closed { dirty: bool },
}

/// The menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    pub open: bool,
    pub tab: Tab,
    /// The tab's rows.
    pub rows: Vec<Row>,
    /// The focused one.
    pub row: usize,
    /// How far the rows are scrolled, in the view's units.
    pub scroll: i32,
    /// What the mouse is over, where that is no row.
    pub hover: Option<Hit>,
    /// A button that asks once more was pressed once.
    pub sure: bool,
    /// The list of what the title does not support is open.
    pub unsupported: bool,
    /// A gamepad was used last: the keys' line names its buttons.
    pub by_pad: bool,
    /// A setting changed since the menu opened.
    pub dirty: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Menu {
            open: false,
            tab: Tab::Graphics,
            rows: Tab::Graphics.rows(false),
            row: 0,
            scroll: 0,
            hover: None,
            sure: false,
            unsupported: false,
            by_pad: false,
            dirty: false,
        }
    }
}

impl Menu {
    /// The focused row.
    pub fn focused(&self) -> Option<Row> {
        self.rows.get(self.row).copied()
    }

    /// The field of the focused row.
    pub fn field(&self) -> Option<Field> {
        match self.focused() {
            Some(Row::Set(field)) => Some(field),
            _ => None,
        }
    }

    /// What `key` does with the menu open or closed. F9 is not the menu's
    /// (the hub cycles the overlay).
    pub fn key(&mut self, key: Key, settings: &mut Settings) -> Effect {
        if key == Key::F10 {
            return self.toggle();
        }
        if !self.open {
            return Effect::None;
        }
        self.hover = None;
        let sure = std::mem::take(&mut self.sure);
        match key {
            Key::Escape => return self.toggle(),
            Key::Up => self.walk(false, |_| true),
            Key::Down => self.walk(true, |_| true),
            Key::First => {
                self.row = self.rows.len() - 1;
                self.walk(true, |_| true);
            }
            Key::Last => {
                self.row = 0;
                self.walk(false, |_| true);
            }
            Key::NextGroup | Key::PreviousGroup => self.walk_group(key == Key::NextGroup),
            Key::NextTab | Key::PreviousTab => {
                self.show(crate::model::step(&Tab::ALL, self.tab, key == Key::NextTab));
            }
            Key::Left | Key::Right | Key::Enter | Key::Reset => return self.act(key, sure, settings),
            Key::F9 | Key::F10 => {}
        }
        Effect::None
    }

    /// Goes to `tab`, its first row.
    pub fn show(&mut self, tab: Tab) {
        self.tab = tab;
        self.rows = tab.rows(self.unsupported);
        self.sure = false;
        self.row = self.rows.iter().position(|row| row.stops()).unwrap_or(0);
        self.scroll = 0;
    }

    /// Goes to `field`, wherever it is.
    pub fn show_field(&mut self, field: Field) {
        let state = if let Field::Title(index) = field { KNOBS.get(index).map(|k| k.state) } else { None };
        self.unsupported |= matches!(state, Some(State::NoEffect(_) | State::Locked(_)));
        self.show(Tab::of(field));
        self.row = self.rows.iter().position(|row| *row == Row::Set(field)).unwrap_or(self.row);
        self.follow();
    }

    /// Goes to the place `at` of [`Menu::jumps`]: its first row, with the
    /// heading at the top of the list.
    pub fn jump(&mut self, at: usize) {
        self.row = at;
        if !self.rows.get(at).is_some_and(|row| row.stops()) {
            self.walk(true, |_| true);
        }
        self.scroll_to(menu_view::top_of(&self.rows, at));
    }

    /// The places listed beside the rows, by row: every heading, and the
    /// title's unsupported settings as one.
    pub fn jumps(&self) -> impl Iterator<Item = (usize, &'static str)> {
        let mut last = false;
        self.rows.iter().enumerate().filter_map(move |(at, row)| match row {
            Row::Heading(group) if !last => Some((at, group.label())),
            Row::Button(Action::Unsupported) => {
                last = true;
                Some((at, enginehook_text::t::F10_UNSUPPORTED_SHORT.get()))
            }
            _ => None,
        })
    }

    /// The next row the focus stops at, round the ends, that `kind` takes.
    fn walk(&mut self, down: bool, kind: impl Fn(&Self) -> bool) {
        let count = self.rows.len();
        for _ in 0..count {
            self.row = if down { (self.row + 1) % count } else { (self.row + count - 1) % count };
            if self.rows[self.row].stops() && kind(self) {
                break;
            }
        }
        self.follow();
    }

    /// The first row of the next group or of the one before; the rows above
    /// the first heading count as one.
    fn walk_group(&mut self, down: bool) {
        self.walk(down, |menu| menu.row == 0 || !menu.rows[menu.row - 1].stops());
    }

    /// Left, Right, Enter or Del on the focused row.
    fn act(&mut self, key: Key, sure: bool, settings: &mut Settings) -> Effect {
        let before = settings.clone();
        let field = match self.focused() {
            Some(Row::Set(field)) => {
                let state = if let Field::Title(index) = field { KNOBS.get(index).map(|k| k.state) } else { None };
                match state {
                    Some(State::Elsewhere(to, _)) => {
                        if key == Key::Enter {
                            self.show_field(to);
                        }
                        return Effect::None;
                    }
                    Some(State::NoEffect(_) | State::Locked(_)) => return Effect::None,
                    Some(State::Works) | None => {}
                }
                match key {
                    Key::Reset => settings.reset(field),
                    _ => settings.step(field, key != Key::Left),
                }
                field
            }
            Some(Row::Button(action)) if key == Key::Enter => match action {
                Action::Unsupported => {
                    self.unsupported = !self.unsupported;
                    self.rows = self.tab.rows(self.unsupported);
                    self.scroll = self.scroll.min(menu_view::most_scroll(&self.rows));
                    return Effect::None;
                }
                Action::GiveBack | Action::ResetAdvanced if !sure => {
                    self.sure = true;
                    return Effect::None;
                }
                Action::GiveBack => {
                    settings.reset_graphics();
                    Field::Profile
                }
                Action::ResetAdvanced => {
                    settings.reset_advanced();
                    Field::Profile
                }
            },
            _ => return Effect::None,
        };
        self.changed(&before, settings, field)
    }

    /// The effect of a change of `field` made from `before`.
    fn changed(&mut self, before: &Settings, settings: &Settings, field: Field) -> Effect {
        if settings == before {
            return Effect::None;
        }
        self.dirty = true;
        Effect::Changed(field)
    }

    /// The left mouse button went down on `hit`.
    pub fn press(&mut self, hit: Hit, settings: &mut Settings) -> Effect {
        self.sure &= hit == Hit::Row(self.row);
        match hit {
            Hit::Close => return self.toggle(),
            Hit::Tab(tab) => self.show(tab),
            Hit::Jump(row) => self.jump(row),
            Hit::Less(row) | Hit::More(row) => {
                self.row = row;
                return self.act(if hit == Hit::Less(row) { Key::Left } else { Key::Right }, false, settings);
            }
            Hit::Reset(row) => {
                self.row = row;
                return self.act(Key::Reset, false, settings);
            }
            Hit::Choice(row, at) => {
                self.row = row;
                let Some(field) = self.field() else { return Effect::None };
                let Some(next) = settings.choices(field).into_iter().nth(at) else { return Effect::None };
                let before = std::mem::replace(settings, next);
                return self.changed(&before, settings, field);
            }
            Hit::Row(row) => {
                self.row = row;
                // A value's row is only chosen: its arrows change it.
                let leads = matches!(self.field(), Some(Field::Title(i)) if matches!(KNOBS[i].state, State::Elsewhere(..)));
                if leads || matches!(self.focused(), Some(Row::Button(_))) {
                    let sure = std::mem::take(&mut self.sure);
                    return self.act(Key::Enter, sure, settings);
                }
            }
            Hit::ScrollBar | Hit::Ground => {}
        }
        Effect::None
    }

    fn toggle(&mut self) -> Effect {
        self.open = !self.open;
        (self.hover, self.sure) = (None, false);
        if self.open {
            self.dirty = false;
            Effect::Opened
        } else {
            Effect::Closed { dirty: std::mem::take(&mut self.dirty) }
        }
    }

    /// Scrolls to `to`, as far as the rows go.
    pub fn scroll_to(&mut self, to: i32) {
        self.scroll = to.clamp(0, menu_view::most_scroll(&self.rows));
    }

    /// Puts the focus on `row` and scrolls to it.
    pub fn show_row(&mut self, row: usize) {
        self.row = row;
        self.follow();
    }

    /// Keeps the focused row in view, with its heading.
    fn follow(&mut self) {
        let mut first = self.row;
        while first > 0 && !self.rows[first - 1].stops() {
            first -= 1;
        }
        let (top, bottom) = (menu_view::top_of(&self.rows, first), menu_view::top_of(&self.rows, self.row + 1));
        if top < self.scroll {
            self.scroll_to(top);
        } else if bottom > self.scroll + menu_view::LIST_H {
            self.scroll_to(bottom - menu_view::LIST_H);
        }
    }
}
