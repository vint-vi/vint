//! What the pointer, the keyboard and a pad do to the window's state. Nothing
//! here talks to Windows: what needs it comes back as a [`Do`].
//!
//! The three inputs change the same state and can be mixed at any moment; the
//! one used last only decides what is shown ([`Input`]): the focus ring and
//! the hints for the keyboard and a pad, neither for the mouse.

use std::path::PathBuf;

use enginehook_host::config::file::Folder;
use enginehook_settings::group::State;
use enginehook_settings::menu::Action as Deed;
use enginehook_settings::model::Field;
use windows_sys::Win32::UI::Input::KeyboardAndMouse as vk;

use super::app::App;
use super::browse::Browse;
use super::guide::{self, Step};
use super::options::{Group, Item, place_of};
use super::pad::Press;
use super::page_settings;
use super::pages::{self, Frame, Open, View};
use super::scene::{Family, Hot, Id, Input, Page, Scene, Way};
use super::session::Kind;
use super::words;

/// What the window has to do after an input.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Do {
    Nothing,
    /// The state changed: draw it.
    Draw,
    /// A folder changed: look at the disks again.
    Look,
    /// Ask for a folder with Windows' own window.
    Pick(Folder),
    OpenFolder(Wanted),
    OpenText(PathBuf),
    /// Show the guide on upscalers.
    OpenGuide,
    /// Put this text on the clipboard.
    Copy(String),
    /// Take what is written in the path field.
    TakePath,
    Start(Kind),
    DeleteOldShaders,
    /// Over the whole screen, or back into a window.
    FullScreen,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wanted {
    Logs,
    Data,
}

pub(super) struct Ui {
    pub app: App,
    pub page: Page,
    group: usize,
    scroll: i32,
    open: Option<Open>,
    /// The row of the Keys page that waits for a key.
    waits: Option<usize>,
    /// What is searched in the settings.
    find: String,
    unsupported: bool,
    /// The row of the button that asks for a second press.
    sure: Option<usize>,
    hover: Option<Id>,
    pressed: Option<Id>,
    pub focus: Option<Id>,
    /// What was used last.
    pub input: Input,
    /// Where the pointer was last seen: a message without a move is no use of the mouse.
    pointer: Option<(i32, i32)>,
    /// The animation's frame, set by the window while something waits.
    pub phase: Option<u32>,
    /// The client area in units, set by the window.
    pub frame: Frame,
    /// The step of the first start's guide, while it leads.
    pub guide: Option<Step>,
    /// The first look at the disks has been taken into the guide.
    led: bool,
    /// The launcher's own list of folders, while it is open.
    pub browse: Option<Browse>,
    /// The last change moved something under the hand (a scroll, a letter):
    /// the window draws it at once, without a fade.
    pub quick: bool,
}

/// See [`Ui::place`].
pub(super) type Place = (Page, usize, Option<Step>, bool, bool, Option<usize>);

fn in_rail(id: Id) -> bool {
    matches!(id, Id::Tab(_) | Id::Group(_) | Id::Find | Id::ClearFind)
}

impl Ui {
    pub fn new(app: App) -> Self {
        let guide = guide::wanted(&app).then_some(Step::Folder);
        Ui {
            app,
            page: Page::Play,
            group: 0,
            scroll: 0,
            open: None,
            waits: None,
            find: String::new(),
            unsupported: false,
            sure: None,
            hover: None,
            pressed: None,
            focus: None,
            input: Input::Mouse,
            pointer: None,
            phase: None,
            frame: Frame::SMALLEST,
            guide,
            led: false,
            browse: None,
            quick: false,
        }
    }

    pub fn scene(&self) -> Scene {
        // The mouse needs no ring, but a field that takes letters says so.
        let focus = self.focus.filter(|id| self.input != Input::Mouse || *id == Id::Find);
        let hot = Hot { hover: self.hover, pressed: self.pressed, focus, input: self.input };
        pages::animated(&self.app, &self.view(hot), self.phase)
    }

    /// Where the player is. The window fades from one place to another;
    /// what changes inside a place (the focus, a value, a count) is drawn at once.
    pub fn place(&self) -> Place {
        (self.page, self.group, self.guide, self.browse.is_some(), self.app.preparing.is_some(), self.open.map(|open| open.row))
    }

    fn view(&self, hot: Hot) -> View<'_> {
        View {
            frame: self.frame,
            page: self.page,
            group: self.group,
            scroll: self.scroll,
            open: self.open,
            waits: self.waits,
            find: self.find.clone(),
            unsupported: self.unsupported,
            sure: self.sure,
            guide: self.guide,
            browse: self.browse.as_ref(),
            hot,
        }
    }

    /// The state changed without an input (the disks were looked at, a
    /// preparation ended): the guide follows it.
    pub fn settle(&mut self) {
        if self.guide.is_some() {
            if self.app.misplaced.is_some() || guide::over(&self.app) {
                // Nothing to lead to: the Play page says the rest.
                (self.guide, self.browse, self.focus) = (None, None, Some(Id::Play));
            } else if !self.led && self.guide == Some(Step::Folder) && self.app.game.starts() {
                // The game lies beside the program: that step is done.
                self.guide = Some(Step::Pc);
            }
        }
        self.led |= self.app.game != super::game_folder::State::Checking;
    }

    fn listed(&self) -> Option<Group> {
        page_settings::listed(&self.app, self.group, &self.find, self.unsupported)
    }

    fn item(&self, row: usize) -> Option<Item> {
        self.listed()?.items.get(row).copied()
    }

    /// Nothing but the page in hand can be used: a preparation, the guide,
    /// the list of folders.
    fn bound(&self) -> bool {
        self.app.preparing.is_some() || self.guide.is_some() || self.browse.is_some()
    }

    /// Searches for `find`; empty: the group again.
    fn search(&mut self, find: String) -> Do {
        (self.scroll, self.open, self.sure, self.quick) = (0, None, None, true);
        if !find.trim().is_empty() {
            self.page = Page::Settings;
        }
        self.find = find;
        self.go(Some(Id::Find))
    }

    /// A letter Windows made of the last key. `None`: not ours.
    pub fn letter(&mut self, letter: char) -> Option<Do> {
        let in_field = self.focus == Some(Id::Find);
        let writes = in_field || letter.is_alphanumeric();
        let here = (self.page == Page::Settings || in_field) && !self.bound() && self.open.is_none() && self.waits.is_none();
        if !here || !writes || letter.is_control() || self.find.chars().count() >= 24 {
            return None;
        }
        let done = self.search(format!("{}{letter}", self.find));
        self.input = Input::Keys;
        Some(done)
    }

    /// Shows the row of `field`.
    fn show_field(&mut self, field: Field) -> Do {
        let Some((group, row)) = place_of(field) else { return Do::Draw };
        self.show_page(Page::Settings, group);
        self.go(Some(Id::Row(row)))
    }

    pub fn show_page(&mut self, page: Page, group: usize) {
        (self.page, self.group, self.scroll, self.open, self.waits, self.sure) = (page, group, 0, None, None, None);
        self.find.clear();
        (self.app.shaders.confirm, self.app.driver_cache.confirm, self.app.asks) = (false, false, false);
    }

    /// Whether the next key or mouse button is a new binding.
    pub fn waits_for_key(&self) -> bool {
        self.waits.is_some()
    }

    /// The key the player pressed for the waiting row; `None`: one the game
    /// cannot read.
    pub fn take_key(&mut self, key: Option<u8>) -> Do {
        let Some(Item::Key(action)) = self.waits.take().and_then(|row| self.item(row)) else { return Do::Draw };
        match key {
            Some(key) if u16::from(key) == vk::VK_ESCAPE => {}
            Some(key) => self.app.set_key(action, Some(key)),
            None => self.app.say(true, words::key_not_readable().to_owned()),
        }
        Do::Draw
    }

    /// The pointer is at a place (`None`: gone).
    pub fn pointer(&mut self, at: Option<(i32, i32)>) -> Do {
        if self.pressed == Some(Id::ScrollBar) {
            return at.map_or(Do::Nothing, |(_, y)| self.drag(y));
        }
        // Windows sends a move for a window that only came under a resting
        // pointer: that is no use of the mouse.
        let moved = at.is_some() && self.pointer.is_some_and(|before| Some(before) != at);
        self.pointer = at.or(self.pointer);
        let shown = self.input != Input::Mouse;
        if shown && !moved && at.is_some() {
            return Do::Nothing;
        }
        if moved {
            self.input = Input::Mouse;
        }
        let now = at.and_then(|(x, y)| self.scene().at(x, y)).filter(|t| t.enabled).map(|t| t.id);
        if now == self.hover && !(moved && shown) {
            return Do::Nothing;
        }
        self.hover = now;
        if let (Some(open), Some(Id::Choice(i))) = (&mut self.open, now) {
            open.at = i;
        }
        Do::Draw
    }

    pub fn press(&mut self, x: i32, y: i32) -> Do {
        (self.input, self.pointer) = (Input::Mouse, Some((x, y)));
        let hit = self.scene().at(x, y).filter(|t| t.enabled).map(|t| t.id);
        if self.open.is_some() && !matches!(hit, Some(Id::Choice(_))) {
            self.open = None;
            return Do::Draw;
        }
        (self.pressed, self.hover) = (hit, hit);
        if let Some(id) = hit.filter(|id| *id != Id::ScrollBar) {
            self.focus = Some(self.stop_of(id));
        }
        if hit == Some(Id::ScrollBar) { self.drag(y) } else { Do::Draw }
    }

    /// The place the keyboard goes on from after a click on `id`.
    fn stop_of(&self, id: Id) -> Id {
        match id {
            Id::Less(i) | Id::More(i) | Id::Reset(i) => Id::Row(i),
            Id::ClearFind => Id::Find,
            // Who searches and looks at another page goes on writing.
            Id::Tab(_) | Id::Group(_) if self.focus == Some(Id::Find) => Id::Find,
            Id::Choice(_) => self.focus.unwrap_or(id),
            _ => id,
        }
    }

    pub fn release(&mut self, x: i32, y: i32) -> Do {
        let Some(id) = self.pressed.take() else { return Do::Nothing };
        let hit = self.scene().at(x, y).map(|t| t.id);
        if hit == Some(id) && id != Id::ScrollBar { self.act(id) } else { Do::Draw }
    }

    /// The middle of the scroll bar's thumb goes to `y`.
    fn drag(&mut self, y: i32) -> Do {
        let Some((area, height)) = self.scene().list else { return Do::Nothing };
        let len = (area.h * area.h / height.max(1)).max(32);
        let room = (area.h - len).max(1);
        self.scroll_to((y - area.y - len / 2).clamp(0, room) * (height - area.h) / room)
    }

    pub fn wheel(&mut self, down: i32) -> Do {
        if self.open.is_some() { Do::Nothing } else { self.scroll_to(self.now_scroll() + down) }
    }

    /// How far the list in sight is scrolled.
    fn now_scroll(&self) -> i32 {
        self.browse.as_ref().map_or(self.scroll, |b| b.scroll)
    }

    fn scroll_to(&mut self, to: i32) -> Do {
        let most = self.scene().list.map_or(0, |(area, height)| (height - area.h).max(0));
        let to = to.clamp(0, most);
        self.quick |= to != self.now_scroll();
        match &mut self.browse {
            Some(browse) => browse.scroll = to,
            None => self.scroll = to,
        }
        Do::Draw
    }

    /// Scrolls until the focused row shows.
    fn follow(&mut self) {
        let scene = self.scene();
        let Some(((area, _), target)) = scene.list.zip(self.focus.and_then(|id| scene.find(id))) else { return };
        if !matches!(target.id, Id::Row(_) | Id::Deed(_) | Id::Pick(_) | Id::Unset(_) | Id::Entry(_) | Id::BrowseUp) {
            return;
        }
        let (above, below) = (area.y - target.area.y, target.area.bottom() - area.bottom());
        if above > 0 {
            self.scroll_to(self.now_scroll() - above);
        } else if below > 0 {
            self.scroll_to(self.now_scroll() + below);
        }
    }

    /// A key of the keyboard. `None`: not ours, the field or Windows may have it.
    pub fn key(&mut self, key: u16, shift: bool) -> Option<Do> {
        let done = self.press_key(key, shift)?;
        self.input = Input::Keys;
        Some(done)
    }

    fn press_key(&mut self, key: u16, shift: bool) -> Option<Do> {
        if key == vk::VK_F11 {
            return Some(Do::FullScreen);
        }
        if self.open.is_some() {
            return Some(self.key_in_list(key));
        }
        let preparing = self.app.preparing.is_some();
        let in_field = self.focus == Some(Id::GamePath);
        let searches = self.page == Page::Settings && !self.bound();
        let done = match key {
            vk::VK_TAB => {
                let next = self.scene().next_stop(self.focus, !shift);
                self.go(next)
            }
            // Only its button stops a preparation.
            vk::VK_ESCAPE | vk::VK_F5 if preparing => Do::Nothing,
            vk::VK_ESCAPE => self.back(false),
            vk::VK_RETURN if in_field => Do::TakePath,
            _ if in_field => return None,
            vk::VK_BACK if self.browse.is_some() => self.back(true),
            vk::VK_BACK if searches => {
                let mut find = self.find.clone();
                if find.pop().is_none() { Do::Nothing } else { self.search(find) }
            }
            // Down from what is searched goes to what was found.
            vk::VK_RETURN | vk::VK_DOWN if self.focus == Some(Id::Find) && !self.find.is_empty() => {
                let first = self.into_page();
                self.go(first.or(self.focus))
            }
            _ if self.focus == Some(Id::Find) && key != vk::VK_UP && key != vk::VK_DOWN => return None,
            vk::VK_RETURN | vk::VK_SPACE => {
                let scene = self.scene();
                match self.focus.filter(|id| scene.find(*id).is_some_and(|t| t.enabled)) {
                    Some(id) => self.act(id),
                    None => self.go(self.home()),
                }
            }
            vk::VK_UP => self.step(Way::Up),
            vk::VK_DOWN => self.step(Way::Down),
            vk::VK_LEFT => self.step(Way::Left),
            vk::VK_RIGHT => self.step(Way::Right),
            vk::VK_DELETE => {
                if let Some((Id::Row(row), item)) = self.focus.zip(self.focused_item()) {
                    if let Item::Key(action) = item {
                        self.app.set_key(action, None);
                    } else {
                        self.app.reset(item);
                    }
                    self.focus = Some(Id::Row(row));
                }
                Do::Draw
            }
            vk::VK_PRIOR => self.wheel(-300),
            vk::VK_NEXT => self.wheel(300),
            vk::VK_F5 => Do::Look,
            _ => return None,
        };
        Some(done)
    }

    /// A button of a pad of `family`.
    pub fn pad(&mut self, press: Press, family: Family) -> Do {
        (self.input, self.hover) = (Input::Pad(family), None);
        if self.waits.is_some() {
            // The row waits for a key of the keyboard: only "back" is the pad's.
            return if press == Press::Back { self.take_key(Some(vk::VK_ESCAPE as u8)) } else { Do::Draw };
        }
        let key = |ui: &mut Ui, key: u16| ui.press_key(key, false).unwrap_or(Do::Draw);
        match press {
            Press::View => Do::FullScreen,
            Press::Way(way) if self.open.is_some() => match way {
                Way::Up => self.key_in_list(vk::VK_UP),
                Way::Down => self.key_in_list(vk::VK_DOWN),
                _ => Do::Draw,
            },
            Press::Way(way) => self.step(way),
            Press::Accept => key(self, vk::VK_RETURN),
            Press::Back if self.app.preparing.is_some() => Do::Draw,
            Press::Back => self.back(true),
            Press::Third if self.browse.is_some() && self.open.is_none() => self.act(Id::BrowseTake),
            Press::Fourth if self.open.is_none() => key(self, vk::VK_DELETE),
            Press::Previous | Press::Next if !self.bound() && self.open.is_none() => {
                let next = self.scene().next_of(Some(self.rail_entry()), press == Press::Next, |id| matches!(id, Id::Tab(_) | Id::Group(_)));
                self.to_rail(next)
            }
            Press::Menu if !self.bound() && self.open.is_none() => {
                self.show_page(Page::Play, 0);
                self.go(self.home())
            }
            _ => Do::Draw,
        }
    }

    fn focused_item(&self) -> Option<Item> {
        if let Some(Id::Row(row)) = self.focus { self.item(row) } else { None }
    }

    fn go(&mut self, to: Option<Id>) -> Do {
        self.focus = to;
        if self.input == Input::Mouse {
            self.input = Input::Keys;
        }
        self.follow();
        Do::Draw
    }

    /// The rail's entry of the page in sight.
    fn rail_entry(&self) -> Id {
        if self.page == Page::Play { Id::Tab(Page::Play) } else { Id::Group(self.group) }
    }

    /// Goes to an entry of the rail and shows its page.
    fn to_rail(&mut self, entry: Option<Id>) -> Do {
        match entry {
            Some(Id::Group(group)) => self.show_page(Page::Settings, group),
            Some(Id::Tab(page)) => self.show_page(page, 0),
            _ => {}
        }
        self.go(entry)
    }

    /// Where the keyboard or a pad starts on what is in sight.
    fn home(&self) -> Option<Id> {
        let scene = self.scene();
        let usable = |id: Id| scene.find(id).is_some_and(|t| t.enabled && t.stop);
        let wished: &[Id] = if self.browse.is_some() {
            &[Id::Entry(0), Id::BrowseUp, Id::BrowseTake, Id::BrowseCancel]
        } else if self.app.preparing.is_some() {
            &[Id::Stop]
        } else if self.guide.is_some() {
            &[Id::Next, Id::Pick(Folder::Game), Id::SkipGuide]
        } else if self.page == Page::Play {
            &[Id::Play, Id::Pick(Folder::Game), Id::Tab(Page::Play)]
        } else {
            &[]
        };
        wished.iter().copied().find(|id| usable(*id)).or_else(|| Some(self.rail_entry()).filter(|id| usable(*id))).or_else(|| scene.next_stop(None, true))
    }

    /// The first control of the page, coming from the rail.
    fn into_page(&self) -> Option<Id> {
        let scene = self.scene();
        match self.page {
            Page::Settings => scene.next_of(None, true, |id| matches!(id, Id::Row(_) | Id::Deed(_) | Id::Unset(_) | Id::Pick(_))),
            Page::Play => [Id::Play, Id::Pick(Folder::Game)].into_iter().find(|id| scene.find(*id).is_some_and(|t| t.enabled)).or_else(|| scene.next_of(None, true, |id| !in_rail(id))),
        }
    }

    /// One step of the arrow keys, the pad's cross or its stick.
    fn step(&mut self, way: Way) -> Do {
        let scene = self.scene();
        let Some(focus) = self.focus.filter(|id| scene.find(*id).is_some_and(|t| t.enabled)) else {
            return self.go(self.home());
        };
        let forward = matches!(way, Way::Down | Way::Right);
        let upright = matches!(way, Way::Up | Way::Down);
        match focus {
            Id::Row(_) | Id::Deed(_) if upright => self.go(scene.next_of(Some(focus), forward, |id| matches!(id, Id::Row(_) | Id::Deed(_)))),
            Id::Row(_) => {
                if let Some(item) = self.focused_item() {
                    self.app.step(item, forward);
                }
                self.go(Some(focus))
            }
            Id::Entry(_) | Id::BrowseUp if upright => {
                let next = scene.next_of(Some(focus), forward, |id| matches!(id, Id::Entry(_) | Id::BrowseUp));
                // The list has ends: past the last folder are the buttons.
                let top = |id: Id| scene.find(id).map_or(0, |t| t.area.y);
                let wrapped = next.is_none_or(|next| if forward { top(next) <= top(focus) } else { top(next) >= top(focus) });
                if wrapped && forward { self.go(Some(Id::BrowseTake)) } else if wrapped { Do::Draw } else { self.go(next) }
            }
            Id::Tab(_) | Id::Group(_) | Id::Find if upright => {
                // A pad writes nothing: it passes the search field by.
                let field = !matches!(self.input, Input::Pad(_));
                let next = scene.next_of(Some(focus), forward, |id| matches!(id, Id::Tab(_) | Id::Group(_)) || (field && id == Id::Find));
                self.to_rail(next)
            }
            Id::Tab(_) | Id::Group(_) | Id::Find if way == Way::Right => {
                let first = self.into_page();
                self.go(first.or(Some(focus)))
            }
            Id::Tab(_) | Id::Group(_) | Id::Find => Do::Draw,
            _ => match scene.toward(focus, way, |id| !in_rail(id)) {
                Some(next) => self.go(Some(next)),
                None if way == Way::Left && !self.bound() => self.go(Some(self.rail_entry())),
                None if way == Way::Up && matches!(focus, Id::BrowseTake | Id::BrowseCancel) => {
                    let last = scene.next_of(None, false, |id| matches!(id, Id::Entry(_) | Id::BrowseUp));
                    self.go(last.or(Some(focus)))
                }
                None => Do::Draw,
            },
        }
    }

    /// Esc, or a pad's "back": out of what is open, then a level up.
    fn back(&mut self, pad: bool) -> Do {
        if self.open.take().is_some() {
            return Do::Draw;
        }
        if self.waits.is_some() {
            return self.take_key(Some(vk::VK_ESCAPE as u8));
        }
        if self.app.asks {
            return self.act(Id::Dismiss);
        }
        if let Some(browse) = &mut self.browse {
            self.quick = true;
            return match browse.up() {
                Some(came_from) => self.go(Some(Id::Entry(came_from))),
                None => self.act(Id::BrowseCancel),
            };
        }
        if !self.find.is_empty() {
            return self.search(String::new());
        }
        if let Some(step) = self.guide {
            return match step.before() {
                Some(before) => {
                    self.guide = Some(before);
                    self.go(self.home())
                }
                None if pad => Do::Draw,
                None => Do::Close,
            };
        }
        match self.page {
            // A pad goes back a level at a time: the rows, the rail, Play.
            Page::Settings if pad && !self.focus.is_some_and(in_rail) => self.go(Some(self.rail_entry())),
            Page::Settings => {
                self.show_page(Page::Play, 0);
                self.go(Some(Id::Tab(Page::Play)))
            }
            Page::Play if pad => self.go(self.home()),
            Page::Play => Do::Close,
        }
    }

    fn key_in_list(&mut self, key: u16) -> Do {
        let Some(mut open) = self.open else { return Do::Nothing };
        let count = self.item(open.row).map_or(1, |i| i.entries(&self.app).len()).max(1);
        match key {
            vk::VK_UP => open.at = (open.at + count - 1) % count,
            vk::VK_DOWN => open.at = (open.at + 1) % count,
            vk::VK_HOME => open.at = 0,
            vk::VK_END => open.at = count - 1,
            vk::VK_RETURN | vk::VK_SPACE => return self.act(Id::Choice(open.at)),
            _ => {
                self.open = None;
                return Do::Draw;
            }
        }
        self.open = Some(open);
        Do::Draw
    }

    /// The setting of ours that decides row `row`.
    fn leads(&self, row: usize) -> Option<Field> {
        if let State::Elsewhere(to, _) = self.item(row)?.state() { Some(to) } else { None }
    }

    /// What pressing `id` does.
    fn act(&mut self, id: Id) -> Do {
        let sure = self.sure.take();
        match id {
            Id::Tab(page) => self.show_page(page, 0),
            Id::Group(group) => self.show_page(Page::Settings, group),
            Id::ToSettings => {
                self.show_page(Page::Settings, 0);
                self.focus = Some(Id::Group(0));
            }
            Id::GamePath | Id::ScrollBar => {}
            Id::Find => return self.go(Some(id)),
            Id::ClearFind => return self.search(String::new()),
            Id::Topic(row) => {
                let width = self.frame.page().w;
                let to = self.listed().map_or(0, |group| page_settings::top_of(&self.app, &group, row, width));
                return self.scroll_to(to);
            }
            Id::Reset(row) => {
                if let Some(item) = self.item(row) {
                    self.app.reset(item);
                }
            }
            Id::Deed(row) => match self.item(row) {
                Some(Item::Deed(Deed::Unsupported)) => self.unsupported = !self.unsupported,
                Some(Item::Deed(_)) if sure != Some(row) => self.sure = Some(row),
                Some(Item::Deed(Deed::GiveBack)) => self.app.change(|s| s.reset_graphics()),
                Some(Item::Deed(Deed::ResetAdvanced)) => self.app.change(|s| s.reset_advanced()),
                _ => {}
            },
            // Windows' own window takes no pad: the launcher's list does.
            Id::Pick(folder) if matches!(self.input, Input::Pad(_)) => {
                let from = self.app.config.as_ref().map(|c| c.folder(folder)).unwrap_or_default();
                self.browse = Some(Browse::open(folder, &from));
                self.focus = self.home();
            }
            Id::Pick(folder) => return Do::Pick(folder),
            Id::Entry(index) => {
                if let Some(browse) = &mut self.browse {
                    browse.enter(index);
                    self.quick = true;
                }
                self.focus = self.home();
            }
            Id::BrowseUp => return self.back(true),
            Id::BrowseTake | Id::BrowseCancel => {
                let Some(browse) = self.browse.take() else { return Do::Draw };
                self.focus = Some(Id::Pick(browse.folder));
                if let (Id::BrowseTake, Some(taken)) = (id, browse.taken()) {
                    self.app.set_folder(browse.folder, Some(taken));
                    return Do::Look;
                }
            }
            Id::Next => match self.guide {
                Some(Step::Prepare) => return Do::Start(Kind::Prepare),
                Some(step) => {
                    self.guide = step.after();
                    self.focus = self.home();
                }
                None => {}
            },
            Id::Back => {
                self.guide = self.guide.and_then(Step::before).or(self.guide);
                self.focus = self.home();
            }
            Id::SkipGuide => {
                self.guide = None;
                self.focus = self.home();
            }
            Id::Unset(folder) => {
                self.app.set_folder(folder, None);
                return Do::Look;
            }
            Id::OpenConfig => return enginehook_host::Config::file_path().map_or(Do::Nothing, Do::OpenText),
            Id::OpenSettings => return self.app.settings_path().map_or(Do::Nothing, Do::OpenText),
            Id::OpenLog => return self.app.failure.as_ref().and_then(|f| f.log.clone()).map_or(Do::Nothing, Do::OpenText),
            Id::OpenLogs => return Do::OpenFolder(Wanted::Logs),
            Id::OpenData => return Do::OpenFolder(Wanted::Data),
            Id::Dismiss => {
                if std::mem::take(&mut self.app.asks) {
                    // The question goes; what it covered is there again.
                } else if self.app.failure.take().is_none() && self.app.result.take().is_none() {
                    self.app.notice = None;
                }
                self.focus = self.home();
            }
            Id::ReplaceSettings => self.app.replace_settings(),
            Id::Play if self.app.untested().is_some() => {
                self.app.asks = true;
                // The safe answer first.
                self.focus = Some(Id::Dismiss);
            }
            Id::Play | Id::StartAnyway => return Do::Start(Kind::Play),
            Id::PlayDefaults => {
                if self.app.leave_untested() {
                    return Do::Start(Kind::Play);
                }
                self.focus = self.home();
            }
            Id::Benchmark => return Do::Start(Kind::Benchmark),
            Id::CopyResult => return self.app.result.as_ref().map_or(Do::Nothing, |r| Do::Copy(r.text.clone())),
            Id::OpenResult => return self.app.result.as_ref().map_or(Do::Nothing, |r| Do::OpenText(r.file.clone())),
            Id::Prepare => return Do::Start(Kind::Prepare),
            Id::CleanCache | Id::KeepCache => {
                self.app.driver_cache.confirm = id == Id::CleanCache;
                self.focus = Some(if id == Id::CleanCache { Id::KeepCache } else { Id::CleanCache });
            }
            Id::CleanNow => return Do::Start(Kind::Clean),
            Id::Stop | Id::Skip => {
                if let Some(session) = &self.app.preparing {
                    if id == Id::Stop { session.stop() } else { session.skip() }
                }
            }
            Id::OldShaders | Id::KeepOld => {
                self.app.shaders.confirm = id == Id::OldShaders;
                // The safe answer first.
                self.focus = Some(if id == Id::OldShaders { Id::KeepOld } else { Id::OldShaders });
            }
            Id::DeleteOld => return Do::DeleteOldShaders,
            Id::Less(row) | Id::More(row) | Id::Row(row) if self.leads(row).is_some() => {
                return self.leads(row).map_or(Do::Draw, |to| self.show_field(to));
            }
            Id::Less(row) | Id::More(row) => {
                if let Some(item) = self.item(row) {
                    self.app.step(item, id == Id::More(row));
                }
            }
            Id::Row(row) => match self.item(row) {
                Some(Item::Folder(_) | Item::OldShaders) | None => {}
                Some(Item::Key(_)) => self.waits = Some(row),
                Some(item) if item.switch(&self.app).is_some() => self.app.step(item, true),
                Some(item) => self.open = Some(Open { row, at: item.current(&self.app).unwrap_or(0) }),
            },
            Id::Choice(at) => {
                if let Some(item) = self.open.take().and_then(|o| self.item(o.row)) {
                    if item.guide().is_some() && at == item.choices(&self.app).len() {
                        return Do::OpenGuide;
                    }
                    self.app.choose(item, at);
                }
            }
        }
        // A row may have become locked, or a group shorter.
        let quick = self.quick;
        let done = self.scroll_to(self.now_scroll());
        self.quick = quick;
        done
    }
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
