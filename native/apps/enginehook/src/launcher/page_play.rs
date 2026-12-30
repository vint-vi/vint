//! The Play page: the state in large words, one large Play with what a press
//! will do under it, then the game folder, a summary of the settings and the
//! room for the conversion. A message (an error, a failed start, the
//! benchmark's result) takes the place of the large words.

use enginehook_host::config::file::Folder;
use enginehook_settings::layout::value_text;
use enginehook_settings::model::{Field, Settings};
use enginehook_settings::profiles::Profile;

use super::app::App;
use super::canvas::{Fit, Rect};
use super::game_folder::State;
use super::palette as p;
use super::scene::{BODY, Button, HEAD, Id, SMALL, STRONG, Scene};
use super::words;

const GAP: i32 = 12;
const ALERT: i32 = 118;
// VINT, 2026-12-30. Use the shared high-DPI heading height.
const HEADLINE: i32 = super::scene::HEAD_HEIGHT;
const PLAY: i32 = 76;
const GAME: i32 = 160;
const CARDS: i32 = 172;

pub(super) fn build(app: &App, s: &mut Scene, area: Rect) {
    let message = message(app);
    let top = if message.is_some() { ALERT } else { HEADLINE };
    // What the page needs; the rest of a higher window goes between its parts.
    let needed = top + 8 + PLAY + 10 + 24 + 18 + GAME + GAP + CARDS;
    let air = ((area.h - needed) / 3).clamp(0, 22);
    let mut y = area.y;
    match &message {
        Some(message) => alert(s, Rect::new(area.x, y, area.w, ALERT), message),
        None => s.text(Rect::new(area.x, y, area.w, HEADLINE), headline(app), HEAD, Fit::Left, p::TEXT),
    }
    y += top + 8 + air;
    play_row(app, s, Rect::new(area.x, y, area.w, PLAY + 10 + 24));
    y += PLAY + 10 + 24 + 18 + air;
    game_card(app, s, Rect::new(area.x, y, area.w, GAME));
    y += GAME + GAP;
    let half = (area.w - GAP) / 2;
    // Converted, with nothing to offer: the line under Play has said it,
    // and the picture's card takes the room.
    let room = app.room.filter(|room| !room.converted || room.is_short());
    if room.is_none() && app.room.is_some() && app.driver_cache.text().is_none() {
        return display_card(app, s, Rect::new(area.x, y, area.w, CARDS));
    }
    display_card(app, s, Rect::new(area.x, y, half, CARDS));
    files_card(app, s, Rect::new(area.x + half + GAP, y, area.w - half - GAP, CARDS));
}

/// The state in large words.
fn headline(app: &App) -> &'static str {
    if app.config.is_err() {
        return words::play_head_bad_config();
    }
    match &app.game {
        State::Found(_) => words::play_head_ready(),
        State::NotChosen => words::play_head_no_folder(),
        State::Checking => words::play_head_checking(),
        state => state.title(),
    }
}

pub(super) struct Message {
    /// [`p::ERROR`], [`p::WARNING`] or [`p::GOOD`].
    pub colour: p::Colour,
    pub title: String,
    pub text: String,
    /// The log's own line, shown small under the words.
    pub raw: Option<String>,
    pub buttons: Vec<(Id, &'static str)>,
}

fn tone(bad: bool) -> p::Colour {
    if bad { p::ERROR } else { p::GOOD }
}

/// The most urgent thing to say.
pub(super) fn message(app: &App) -> Option<Message> {
    // The answer to the press just made.
    if let Some(untested) = app.untested().filter(|_| app.asks) {
        let text = words::untested_text(untested.rows.len(), untested.preset.map(Profile::label));
        let buttons = vec![
            (Id::Dismiss, words::button_cancel()),
            (Id::PlayDefaults, words::button_back_to_defaults()),
            (Id::StartAnyway, words::button_start_anyway()),
        ];
        return Some(Message { colour: p::WARNING, title: words::untested_title().to_owned(), text, raw: None, buttons });
    }
    if let Some(f) = &app.failure {
        let text = f.line.clone().unwrap_or_else(|| match f.log {
            Some(_) => words::failure_no_reason().to_owned(),
            None => words::failure_no_log().to_owned(),
        });
        // Plain words first: what to do, for a stop the PC's setup causes,
        // else the reason the stop itself gives. The log's line stays, small.
        let plain = super::last_error::setup_words(&text).map(str::to_owned).or_else(|| reason_of(&text));
        let (text, raw) = match plain {
            Some(plain) => (plain, Some(text)),
            None => (text, None),
        };
        let mut buttons = vec![(Id::Dismiss, words::button_dismiss())];
        if f.log.is_some() {
            buttons.push((Id::OpenLog, words::button_open_log()));
        }
        return Some(Message { colour: p::ERROR, title: f.title(), text, raw, buttons });
    }
    let dismiss = vec![(Id::Dismiss, words::button_dismiss())];
    // What was just refused goes before the state it leaves.
    if let Some(n) = app.notice.as_ref().filter(|n| n.bad && app.misplaced.is_some()) {
        return Some(Message { colour: p::ERROR, title: n.title.to_owned(), text: n.text.clone(), raw: None, buttons: dismiss });
    }
    if let Some(m) = &app.misplaced {
        let buttons = m.choose.map(|folder| (Id::Pick(folder), words::button_choose())).into_iter().collect();
        return Some(Message { colour: p::ERROR, title: words::misplaced_title().to_owned(), text: m.text.clone(), raw: None, buttons });
    }
    if let Some(result) = &app.result {
        let title = if result.valid { words::benchmark_result() } else { words::benchmark_not_valid() };
        let buttons = vec![(Id::Dismiss, words::button_dismiss()), (Id::OpenResult, words::button_open_file()), (Id::CopyResult, words::button_copy())];
        return Some(Message { colour: tone(!result.valid), title: title.to_owned(), text: result.lines.clone(), raw: None, buttons });
    }
    app.notice.as_ref().map(|n| Message { colour: tone(n.bad), title: n.title.to_owned(), text: n.text.clone(), raw: None, buttons: dismiss })
}

/// The sentence a named stop gives as its reason, with a capital and a full stop.
fn reason_of(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("reason=\"")?;
    let reason = rest.split('"').next()?.trim();
    let mut letters = reason.chars();
    let first = letters.next()?;
    let end = if reason.ends_with(['.', '!', '?']) { "" } else { "." };
    Some(format!("{}{}{end}", first.to_uppercase(), letters.as_str()))
}

pub(super) fn alert(s: &mut Scene, area: Rect, m: &Message) {
    s.card(area);
    s.frame(area, 8, 1, m.colour);
    let width = |label: &str| if label.len() > 14 { 168 } else { 100 };
    let buttons: i32 = m.buttons.iter().map(|(_, label)| width(label) + 8).sum();
    s.state(Rect::new(area.x + 16, area.y + 12, area.w - 40 - buttons, 24), &m.title, m.colour);
    match &m.raw {
        Some(raw) => {
            s.text(Rect::new(area.x + 16, area.y + 44, area.w - 32, 40), m.text.as_str(), BODY, Fit::Wrap, p::TEXT);
            // The whole line is in the log, a press away.
            s.text(Rect::new(area.x + 16, area.y + 90, area.w - 32, 20), raw.as_str(), SMALL, Fit::Path, p::DIM);
        }
        None => s.text(Rect::new(area.x + 16, area.y + 46, area.w - 32, 70), m.text.as_str(), SMALL, Fit::Wrap, p::TEXT),
    }
    let mut right = area.right() - 16;
    for (id, label) in &m.buttons {
        right -= width(label);
        s.button(*id, Rect::new(right, area.y + 8, width(label), 30), label, Button::Plain, true, true);
        right -= 8;
    }
}

/// Play, what a press of it does, and the other things to start.
fn play_row(app: &App, s: &mut Scene, area: Rect) {
    let blocked = app.blocked();
    let play = Rect::new(area.x, area.y, 340, PLAY);
    s.button(Id::Play, play, words::play_button(), Button::Hero, blocked.is_none(), true);
    let side = Rect::new(play.right() + 20, area.y + 1, 170, 34);
    if blocked.is_none() {
        s.button(Id::Benchmark, side, words::benchmark_button(), Button::Plain, true, true);
    }
    s.button(Id::Prepare, Rect { y: side.y + 40, ..side }, words::prepare_button(), Button::Plain, blocked.is_none(), true);
    let folders = app.config.is_ok();
    let far = Rect::new(area.right() - 170, side.y, 170, 34);
    s.button(Id::OpenLogs, far, words::open_logs_button(), Button::Plain, folders, true);
    s.button(Id::OpenData, Rect { y: far.y + 40, ..far }, words::open_data_button(), Button::Plain, folders, true);
    let line = Rect::new(area.x, play.bottom() + 10, area.w, 24);
    match (blocked, app.room) {
        (Some(why), _) if app.game == State::Checking => s.waiting(line, &why, p::DIM),
        (Some(why), _) => s.state(line, &why, p::WARNING),
        (None, None) => s.waiting(line, words::play_state_checking_drive(), p::DIM),
        (None, Some(room)) if room.is_short() => s.state(line, words::play_state_short(), p::WARNING),
        (None, Some(room)) if room.converted => s.state(line, words::play_state_ready(), p::GOOD),
        (None, Some(_)) => s.state(line, words::play_state_first(), p::DIM),
    }
}

fn game_card(app: &App, s: &mut Scene, area: Rect) {
    s.card(area);
    let (x, y, w) = (area.x + 16, area.y, area.w - 32);
    if let Err(why) = &app.config {
        s.state(Rect::new(x, y + 12, w, 26), &words::config_unusable(), p::ERROR);
        s.text(Rect::new(x, y + 44, w, 70), why.as_str(), SMALL, Fit::Wrap, p::TEXT);
        s.button(Id::OpenConfig, Rect::new(area.right() - 126, area.bottom() - 40, 110, 30), words::button_open_file(), Button::Plain, true, true);
        return;
    }
    s.text(Rect::new(x, y + 12, 420, 26), words::game_folder_title(), STRONG, Fit::Left, p::TEXT);
    folder_field(app, s, Rect::new(x, y + 44, w, 34));
    folder_state(app, s, Rect::new(x, y + 86, w, 24));
    let locked = app.folder_locked(Folder::Game);
    let text = locked.map_or_else(|| app.game.detail(), |why| words::locked_then(&why, &app.game.detail()));
    s.text(Rect::new(x, y + 114, w, 38), text, BODY, Fit::Wrap, p::DIM);
}

/// The path's field and the button that asks for the folder.
pub(super) fn folder_field(app: &App, s: &mut Scene, area: Rect) {
    let first = app.game == State::NotChosen;
    let field = Rect::new(area.x, area.y, area.w - 118, area.h);
    s.fill(field, 6, p::RAISED);
    s.frame(field, 6, 1, p::LINE);
    s.edit = Some(Rect::new(field.x + 10, field.y + 8, field.w - 20, 18));
    // A pad cannot write in it.
    let typed = !matches!(s.input(), super::scene::Input::Pad(_));
    s.target(Id::GamePath, field, true, typed);
    s.ring(Id::GamePath, field, 6);
    let look = if first { Button::Main } else { Button::Plain };
    let browse = Rect::new(field.right() + 8, field.y, 110, area.h);
    let usable = app.folder_locked(Folder::Game).is_none();
    s.button(Id::Pick(Folder::Game), browse, if first { words::browse_first() } else { words::browse() }, look, usable, true);
}

/// The folder's state in words, with its mark.
pub(super) fn folder_state(app: &App, s: &mut Scene, area: Rect) {
    let colour = match &app.game {
        State::Found(_) => p::GOOD,
        State::Checking => p::DIM,
        State::NotChosen => p::WARNING,
        _ => p::ERROR,
    };
    if app.game == State::Checking {
        s.waiting(area, app.game.title(), colour);
    } else {
        s.state(area, app.game.title(), colour);
    }
}

/// The settings in four lines.
fn summary(settings: &Settings) -> [String; 4] {
    let value = |f| value_text(settings, f);
    [
        if settings.undecided.any() { words::summary_open().to_owned() } else { settings.scaling_summary() },
        words::summary_frame_cap(value(Field::FpsCap)),
        words::summary_screen(value(Field::Present)),
        words::summary_quality(value(Field::Preset)),
    ]
}

fn display_card(app: &App, s: &mut Scene, area: Rect) {
    s.card(area);
    let (x, w) = (area.x + 16, area.w - 32);
    s.text(Rect::new(x, area.y + 12, w - 100, 24), words::picture_title(), STRONG, Fit::Left, p::TEXT);
    if app.config.is_ok() {
        s.button(Id::ToSettings, Rect::new(area.right() - 96, area.y + 10, 80, 28), words::button_change(), Button::Plain, true, false);
    }
    if app.settings.is_err() {
        s.state(Rect::new(x, area.y + 46, w, 22), words::settings_not_used(), p::WARNING);
        s.text(Rect::new(x, area.y + 74, w, 54), words::settings_not_used_detail(), BODY, Fit::Wrap, p::DIM);
        return;
    }
    // The line of the sizes and the upscaler comes last: it takes two
    // lines in a narrow window.
    let [scaling, rest @ ..] = summary(app.settings_or_default());
    for (line, y) in rest.into_iter().zip((area.y + 44..).step_by(21)) {
        s.text(Rect::new(x, y, w, 20), line, BODY, Fit::Left, p::DIM);
    }
    s.text(Rect::new(x, area.y + 107, w, 40), scaling, BODY, Fit::Wrap, p::DIM);
    if app.first {
        s.text(Rect::new(x, area.y + 150, w, 18), words::first_note(), SMALL, Fit::Left, p::DIM);
    }
}

fn files_card(app: &App, s: &mut Scene, area: Rect) {
    s.card(area);
    let (x, w) = (area.x + 16, area.w - 32);
    let done = app.room.is_some_and(|r| r.converted);
    let title = if done { words::files_title() } else { words::files_title_first() };
    s.text(Rect::new(x, area.y + 12, w, 24), title, STRONG, Fit::Left, p::TEXT);
    let Some(room) = app.room else {
        let mut line = Rect::new(x, area.y + 46, w, 20);
        if let Some(phase) = s.phase {
            s.spinner(Rect::new(x, line.y + 1, 18, 18), phase);
            (line.x, line.w) = (x + 26, w - 26);
        }
        s.text(line, words::checking_drive(), BODY, Fit::Left, p::DIM);
        return;
    };
    let mut y = area.y + 44;
    if room.is_short() {
        s.state(Rect::new(x, y, w, 22), words::not_enough_space(), p::WARNING);
        y += 26;
    }
    if done && !room.is_short() {
        // The line under Play says that the files are converted.
        return driver_cache(app, s, Rect::new(x, y, w, 80), app.blocked().is_none());
    }
    s.text(Rect::new(x, y, w, 54), room.text(), BODY, Fit::Wrap, p::DIM);
    if !done && !room.is_short() {
        s.text(Rect::new(x, y + 58, w, 54), words::first_start_takes_long(), BODY, Fit::Wrap, p::DIM);
    }
}

/// The offer of a clean driver cache, only when there is something to free.
fn driver_cache(app: &App, s: &mut Scene, area: Rect, free: bool) {
    let Some(text) = app.driver_cache.text() else { return };
    s.text(Rect::new(area.x, area.y, area.w, 52), text, SMALL, Fit::Wrap, p::DIM);
    let button = |at: i32| Rect::new(area.x + at * 118, area.bottom() - 28, 110, 28);
    if app.driver_cache.confirm {
        s.button(Id::CleanNow, button(0), words::clean_now(), Button::Plain, free, true);
        s.button(Id::KeepCache, button(1), words::button_cancel(), Button::Plain, true, true);
    } else {
        s.button(Id::CleanCache, button(0), words::clean_cache(), Button::Plain, free, true);
    }
}
