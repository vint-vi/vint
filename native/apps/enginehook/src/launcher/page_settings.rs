//! A theme of the settings: its rows in a list that scrolls, and the open
//! list of a row's values. The themes themselves are in the rail.

use enginehook_settings::file::FILE_NAME;
use enginehook_settings::group::State;
use enginehook_settings::layout::label_text;
use enginehook_settings::menu::Action as Deed;

use super::app::App;
use super::canvas::{Fit, Rect};
use super::options::{Group, Item, found, groups};
use super::pages::View;
use super::palette as p;
use super::scene::{BODY, Button, HEAD, Id, SMALL, STRONG, Scene, Sign};
use super::words;

/// The value control at a row's right end.
const VALUE: i32 = 268;
const ARROW: i32 = 30;
const LINE: i32 = 16;
const ENTRY: i32 = 28;

/// The width of a row's help in a page of width `page`.
pub(super) fn help_width(page: i32) -> i32 {
    page - VALUE - 64
}

/// The letters that surely fit in a line of help of width `help`: 62 in 380.
fn letters(help: i32) -> usize {
    (help * 62 / 380).max(20) as usize
}

/// What the list shows: a group, or what was found.
pub(super) fn listed(app: &App, group: usize, find: &str, unsupported: bool) -> Option<Group> {
    if find.trim().is_empty() { groups(unsupported).into_iter().nth(group) } else { Some(found(app, find)) }
}

/// The search field, in the rail above the themes.
pub(super) fn search(view: &View<'_>, s: &mut Scene, area: Rect) {
    let typed = !view.find.is_empty();
    s.fill(area, 6, if s.is_hover(Id::Find) { p::RAISED_HOVER } else { p::RAISED });
    let words = Rect::new(area.x + 12, area.y, area.w - 24 - if typed { 30 } else { 0 }, area.h);
    let end = if view.hot.focus == Some(Id::Find) { "|" } else { "" };
    if typed {
        s.text(words, format!("{}{end}", view.find), BODY, Fit::Left, p::TEXT);
    } else {
        s.text(words, format!("{end}{}", words::search_field()), BODY, Fit::Left, p::DIM);
    }
    let clear = if typed { 32 } else { 0 };
    s.target(Id::Find, Rect::new(area.x, area.y, area.w - clear, area.h), true, true);
    if typed {
        s.button(Id::ClearFind, Rect::new(area.right() - 31, area.y + 2, 28, area.h - 4), "\u{2715}", Button::Quiet, true, false);
    }
    s.ring(Id::Find, area, 6);
}

/// The chips of the topics: place, row and name of each.
fn topics(group: &Group, area: Rect) -> Vec<(Rect, usize, &'static str)> {
    let mut out = Vec::new();
    let (mut x, mut y) = (area.x, 0);
    // Those under the last button have the same names again.
    let end = group.items.iter().position(|i| matches!(i, Item::Deed(Deed::Unsupported))).map_or(group.items.len(), |at| at + 1);
    for (row, item) in group.items[..end].iter().enumerate() {
        let name = match item {
            Item::Heading(name) => name,
            Item::Deed(Deed::Unsupported) => words::topic_not_supported(),
            _ => continue,
        };
        let w = 18 + name.chars().count() as i32 * 6;
        if x + w > area.right() {
            (x, y) = (area.x, y + 28);
        }
        out.push((Rect::new(x, y, w, 24), row, name));
        x += w + 4;
    }
    out
}

/// How far down the list row `at` starts, in a page of width `page`.
pub(super) fn top_of(app: &App, group: &Group, at: usize, page: i32) -> i32 {
    group.items.iter().take(at).map(|item| row_height(app, *item, help_width(page))).sum()
}

/// What a pad or the keyboard does on a row.
pub(super) fn hints(app: &App, item: Item) -> Vec<(Sign, &'static str)> {
    let mut out = Vec::new();
    match item {
        Item::Key(_) => out.push((Sign::Accept, words::hint_new_key())),
        _ if item.switch(app).is_some() => out.push((Sign::Accept, words::hint_switch())),
        _ if !item.choices(app).is_empty() => out.extend([(Sign::Sideways, words::hint_change()), (Sign::Accept, words::hint_list())]),
        _ => {}
    }
    if item.locked(app).is_none() && (item.changed(app) || matches!(item, Item::Key(_))) {
        out.push((Sign::Fourth, words::hint_default()));
    }
    out
}

pub(super) fn build(app: &App, view: &View<'_>, s: &mut Scene, area: Rect) {
    let Some(group) = &listed(app, view.group, &view.find, view.unsupported) else { return };
    let help = help_width(area.w);
    // VINT, 2026-12-30. Use the shared high-DPI heading height.
    s.text(Rect::new(area.x, area.y, area.w, super::scene::HEAD_HEIGHT), group.name, HEAD, Fit::Left, p::TEXT);
    s.text(Rect::new(area.x, area.y + 40, area.w, 20), &*group.note, BODY, Fit::Left, if group.warns { p::WARNING } else { p::DIM });
    let mut top = area.y + 72;
    if let (Err(why), true) = (&app.settings, group.items.iter().any(|i| in_settings_file(*i))) {
        broken_file(s, Rect::new(area.x, top, area.w, 96), why);
        top += 108;
    }
    let topics = topics(group, area);
    // The topic at the list's top is the chosen one.
    let here = topics.iter().rev().find(|(_, row, _)| top_of(app, group, *row, area.w) <= view.scroll + 8).map(|(_, row, _)| *row);
    for (area, row, name) in &topics {
        let look = if here == Some(*row) { Button::Chosen } else { Button::Quiet };
        s.button(Id::Topic(*row), Rect { y: top + area.y, ..*area }, name, look, true, false);
    }
    top += topics.last().map_or(0, |(area, ..)| area.bottom() + 8);
    let list = Rect::new(area.x, top, area.w, area.bottom() - 40 - top);
    s.card(list);
    let drop_from = rows(app, view, s, group, list, help);
    footer(app, s, Rect::new(area.x, area.bottom() - 36, area.w, 36));
    if let (Some(open), Some((item, from))) = (view.open, drop_from) {
        drop_down(app, s, item, from, open.at, area);
    }
}

fn in_settings_file(item: Item) -> bool {
    !matches!(item, Item::Heading(_) | Item::Deed(Deed::Unsupported) | Item::Pad(_) | Item::Key(_) | Item::SkipIntro | Item::Folder(_) | Item::OldShaders)
}

fn broken_file(s: &mut Scene, area: Rect, why: &str) {
    s.card(area);
    s.frame(area, 8, 1, p::ERROR);
    let (x, w) = (area.x + 16, area.w - 32);
    s.state(Rect::new(x, area.y + 10, w, 24), &words::settings_file_not_used(FILE_NAME), p::ERROR);
    s.text(Rect::new(x, area.y + 36, w, 18), why, SMALL, Fit::Left, p::TEXT);
    s.text(Rect::new(x, area.y + 62, w - 280, 20), words::settings_correct_or_defaults(), SMALL, Fit::Left, p::DIM);
    s.button(Id::OpenSettings, Rect::new(area.right() - 126, area.y + 56, 110, 30), words::button_open_file(), Button::Plain, true, true);
    s.button(Id::ReplaceSettings, Rect::new(area.right() - 274, area.y + 56, 140, 30), words::button_use_defaults(), Button::Plain, true, true);
}

/// The lines a help text takes in a width of `help`.
fn lines(text: &str, help: i32) -> i32 {
    let most = letters(help);
    let (mut lines, mut used) = (1, 0);
    for word in text.split(' ') {
        let len = word.chars().count();
        if used > 0 && used + 1 + len > most {
            lines += 1;
            used = len;
        } else {
            used += len + usize::from(used > 0);
        }
    }
    lines
}

/// What a row says under its name: why it is locked, or its help.
fn note(app: &App, item: Item) -> String {
    item.locked(app).unwrap_or_else(|| item.help(app))
}

fn row_height(app: &App, item: Item, width: i32) -> i32 {
    match item {
        Item::Heading(_) => return 40,
        Item::Deed(_) => return 58,
        _ => {}
    }
    let help = note(app, item);
    let reason = item.reason().map_or(0, |(_, why)| LINE * lines(&why, width) + 2);
    let path = if matches!(item, Item::Folder(_)) { 26 } else { 0 };
    40 + LINE * lines(&help, width) + reason + path
}

/// The rows; the open one's item and value box come back for its list.
fn rows(app: &App, view: &View<'_>, s: &mut Scene, group: &Group, list: Rect, help_w: i32) -> Option<(Item, Rect)> {
    let mut opened = None;
    let area = list.inset(4);
    s.clip(Some(area));
    let mut y = area.y - view.scroll;
    for (i, &item) in group.items.iter().enumerate() {
        let row = Rect::new(area.x, y, area.w - 12, row_height(app, item, help_w));
        match item {
            Item::Heading(name) => {
                s.text(Rect::new(row.x + 14, y + 12, help_w, 22), name, STRONG, Fit::Left, p::ACCENT);
                s.fill(Rect::new(row.x + 12, row.bottom() - 2, row.w - 24, 1), 0, p::LINE);
                y = row.bottom();
                continue;
            }
            Item::Deed(deed) => {
                self::deed(app, view, s, (i, deed), row);
                y = row.bottom();
                continue;
            }
            _ => {}
        }
        let usable = item.locked(app).is_none() && (app.settings.is_ok() || !in_settings_file(item));
        let help = note(app, item);
        if i > 0 && !matches!(group.items[i - 1], Item::Heading(_)) {
            s.fill(Rect::new(row.x + 12, y, row.w - 24, 1), 0, p::RAISED);
        }
        s.target(Id::Row(i), row, usable, !matches!(item, Item::Folder(_) | Item::OldShaders));
        if usable && item.changed(app) {
            s.fill(Rect::new(row.x + 4, y + 18, 6, 6), 3, p::ACCENT);
            s.button(Id::Reset(i), Rect::new(row.x + 14 + help_w - 56, y + 8, 56, 22), words::button_reset(), Button::Plain, true, false);
        }
        s.text(Rect::new(row.x + 14, y + 11, help_w - 60, 20), item.label(), STRONG, Fit::Left, if usable { p::TEXT } else { p::OFF });
        // A line is a pixel or two higher at some scales (175 %): each has
        // a unit to spare, taken from the air under the row's words.
        let count = lines(&help, help_w);
        let help_area = Rect::new(row.x + 14, y + 32, help_w, LINE * count + 2);
        s.text(Rect { h: help_area.h + count, ..help_area }, help, SMALL, Fit::Wrap, p::DIM);
        if let Some((risk, why)) = item.reason() {
            let count = lines(&why, help_w);
            let area = Rect::new(row.x + 14, help_area.bottom(), help_w, LINE * count + 2 + count);
            s.text(area, why, SMALL, Fit::Wrap, if risk { p::WARNING } else { p::OFF });
        }
        let control = Rect::new(row.right() - VALUE - 12, y + 13, VALUE, 32);
        if let Item::Folder(folder) = item {
            let path = Rect::new(row.x + 14, row.bottom() - 28, row.w - 28, 20);
            s.text(path, item.value(app), BODY, Fit::Path, p::TEXT);
            let set = app.config.as_ref().is_ok_and(|c| *c.chosen(folder) != enginehook_host::config::Chosen::Default);
            s.button(Id::Pick(folder), Rect::new(control.right() - 100, control.y, 100, 30), words::button_change_folder(), Button::Plain, usable, true);
            s.button(Id::Unset(folder), Rect::new(control.right() - 208, control.y, 100, 30), words::button_default(), Button::Plain, usable && set, true);
        } else if let State::Elsewhere(to, _) = item.state() {
            s.button(Id::More(i), control, &words::go_to(label_text(to)), Button::Plain, usable, false);
        } else if !item.state().adjustable() {
            s.text(control.inset(4), item.value(app), BODY, Fit::Centre, p::OFF);
        } else if matches!(item, Item::OldShaders) {
            let button = |w: i32, x: i32| Rect::new(control.right() - x, control.y, w, 30);
            if app.shaders.confirm {
                s.button(Id::DeleteOld, button(100, 208), words::button_delete(), Button::Plain, true, true);
                s.button(Id::KeepOld, button(100, 100), words::button_cancel(), Button::Plain, true, true);
            } else {
                let can = app.shaders.has_old() && !app.shaders.deleting;
                s.button(Id::OldShaders, button(150, 150), words::delete_old_shaders(), Button::Plain, can, true);
            }
        } else if matches!(item, Item::Key(_)) {
            let waits = view.waits == Some(i);
            let over = usable && s.is_hover(Id::Row(i));
            s.fill(control, 6, if over || waits { p::RAISED_HOVER } else if usable { p::RAISED } else { p::RAISED_PRESSED });
            if waits {
                s.frame(control, 6, 1, p::ACCENT);
            }
            let text = if waits { words::press_a_key().to_owned() } else { item.value(app) };
            s.text(control.inset(4), text, BODY, Fit::Centre, if usable { p::TEXT } else { p::OFF });
        } else if let Some(on) = item.switch(app) {
            s.switch(Id::More(i), control, on, usable);
        } else {
            let value = stepper(app, s, item, i, control, usable);
            if view.open.is_some_and(|o| o.row == i) {
                opened = Some((item, value));
            }
        }
        s.ring(Id::Row(i), row.inset(5), 6);
        y = row.bottom();
    }
    let height = y + view.scroll - area.y;
    s.clip(None);
    s.list = Some((area, height));
    scroll_bar(s, area, height, view.scroll);
    opened
}

/// A button over the width of the list; the ones that change much ask twice.
fn deed(app: &App, view: &View<'_>, s: &mut Scene, (i, deed): (usize, Deed), row: Rect) {
    let item = Item::Deed(deed);
    let name = match deed {
        Deed::Unsupported if view.unsupported => words::button_hide(),
        Deed::Unsupported => words::button_show(),
        _ if view.sure == Some(i) => words::press_again(),
        Deed::GiveBack | Deed::ResetAdvanced => words::button_reset(),
    };
    let usable = app.settings.is_ok() || deed == Deed::Unsupported;
    if i > 0 {
        s.fill(Rect::new(row.x + 12, row.y, row.w - 24, 1), 0, p::RAISED);
    }
    s.text(Rect::new(row.x + 14, row.y + 9, row.w - 220, 20), item.label(), STRONG, Fit::Left, p::TEXT);
    s.text(Rect::new(row.x + 14, row.y + 31, row.w - 200, 18), item.help(app), SMALL, Fit::Left, p::DIM);
    s.button(Id::Deed(i), Rect::new(row.right() - 172, row.y + 13, 160, 32), name, Button::Plain, usable, true);
}

/// `<`, the value, `>`. The value's box comes back.
fn stepper(app: &App, s: &mut Scene, item: Item, i: usize, area: Rect, usable: bool) -> Rect {
    let value = Rect::new(area.x + ARROW + 2, area.y, area.w - 2 * ARROW - 4, area.h);
    s.button(Id::Less(i), Rect::new(area.x, area.y, ARROW, area.h), "\u{2039}", Button::Plain, usable, false);
    let over = usable && s.is_hover(Id::Row(i));
    s.fill(value, 6, if over { p::RAISED_HOVER } else if usable { p::RAISED } else { p::RAISED_PRESSED });
    s.text(value.inset(4), item.value(app), BODY, Fit::Centre, if usable { p::TEXT } else { p::OFF });
    s.button(Id::More(i), Rect::new(area.right() - ARROW, area.y, ARROW, area.h), "\u{203A}", Button::Plain, usable, false);
    value
}

pub(super) fn scroll_bar(s: &mut Scene, area: Rect, height: i32, scroll: i32) {
    if height <= area.h {
        return;
    }
    let track = Rect::new(area.right() - 10, area.y, 10, area.h);
    let len = (area.h * area.h / height).max(32);
    let at = (area.h - len) * scroll / (height - area.h);
    let colour = if s.is_hover(Id::ScrollBar) { p::THUMB_HOVER } else { p::LINE };
    s.fill(Rect::new(track.x + 2, track.y + at, 6, len), 3, colour);
    s.target(Id::ScrollBar, track, true, false);
}

fn footer(app: &App, s: &mut Scene, area: Rect) {
    match &app.notice {
        Some(n) => {
            let text = if n.bad { words::error_then(&n.text) } else { n.text.clone() };
            s.text(area, text, SMALL, Fit::Wrap, if n.bad { p::ERROR } else { p::GOOD });
        }
        None if app.first => s.text(area, words::settings_foot_first(), SMALL, Fit::Wrap, p::DIM),
        None => s.text(area, words::settings_foot(), SMALL, Fit::Wrap, p::DIM),
    }
}

/// The open list of a row's values, over the page. Only it takes clicks.
fn drop_down(app: &App, s: &mut Scene, item: Item, from: Rect, at: usize, page: Rect) {
    let choices = item.entries(app);
    let guide = item.guide().map(|_| choices.len() - 1);
    let now = item.current(app);
    for target in &mut s.targets {
        (target.enabled, target.stop) = (false, false);
    }
    s.edit = None;
    let height = choices.len() as i32 * ENTRY + 8;
    let y = (from.bottom() + 4).min(page.bottom() - height).max(8);
    let area = Rect::new(from.x - 10, y, from.w + 20, height);
    s.fill(area, 8, p::PANEL);
    s.frame(area, 8, 1, p::THUMB_HOVER);
    for (i, choice) in choices.into_iter().enumerate() {
        let entry = Rect::new(area.x + 4, area.y + 4 + i as i32 * ENTRY, area.w - 8, ENTRY);
        if i == at {
            s.fill(entry, 5, p::RAISED_HOVER);
        }
        if guide == Some(i) {
            s.fill(Rect::new(entry.x + 4, entry.y, entry.w - 8, 1), 0, p::LINE);
        }
        if now == Some(i) {
            s.text(Rect::new(entry.x + 4, entry.y, 18, ENTRY), "\u{2713}", BODY, Fit::Centre, p::ACCENT);
        }
        // Grey: it cannot be chosen, only read about.
        let colour = if guide == Some(i) { p::DIM } else { p::TEXT };
        s.text(Rect::new(entry.x + 24, entry.y, entry.w - 28, ENTRY), choice, BODY, Fit::Left, colour);
        s.target(Id::Choice(i), entry, true, false);
    }
}
