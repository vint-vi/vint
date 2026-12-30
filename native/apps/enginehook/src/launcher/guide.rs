//! The first start, led: the game folder, what this PC has, the preparation.
//! It uses the window's own frame: the rail shows the numbered steps, the page
//! the step in hand. A player whose settings file exists never sees it, and
//! one who does not want it leaves it with one press.

use enginehook_host::config::file::Folder;

use super::app::App;
use super::canvas::{Fit, Font, Rect};
use super::page_play::{self, alert, folder_field, folder_state};
use super::page_prepare::{self, Preparing};
use super::pages::{Frame, RAIL};
use super::palette as p;
use super::pc::Maker;
use super::scene::{BODY, Button, HEAD, Id, STRONG, Scene};
use super::words;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Folder,
    Pc,
    Prepare,
}

impl Step {
    pub const ALL: [Step; 3] = [Step::Folder, Step::Pc, Step::Prepare];

    fn at(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn name(self) -> &'static str {
        match self {
            Step::Folder => words::guide_step_folder(),
            Step::Pc => words::guide_step_pc(),
            Step::Prepare => words::guide_step_prepare(),
        }
    }

    pub fn before(self) -> Option<Step> {
        self.at().checked_sub(1).map(|at| Step::ALL[at])
    }

    pub fn after(self) -> Option<Step> {
        Step::ALL.get(self.at() + 1).copied()
    }
}

/// Whether this player is led: nobody has settings yet (the game writes them
/// at its first start), and nothing stands in the way that the Play page
/// has to say first.
pub(super) fn wanted(app: &App) -> bool {
    app.first && app.config.is_ok() && app.misplaced.is_none()
}

/// Everything the guide leads to is there already.
pub(super) fn over(app: &App) -> bool {
    app.game.starts() && app.room.is_some_and(|room| room.converted)
}

/// Whether the step's large button can be pressed.
pub(super) fn goes_on(step: Step, app: &App) -> bool {
    match step {
        Step::Folder => app.game.starts(),
        Step::Pc => true,
        Step::Prepare => app.blocked().is_none(),
    }
}

/// The steps in the rail, in place of the pages.
pub(super) fn rail(step: Step, app: &App, s: &mut Scene, frame: Frame) {
    let _ = frame;
    s.text(Rect::new(28, 88, RAIL - 40, 18), words::guide_title(), Font { size: 11, bold: true }, Fit::Left, p::OFF);
    for (i, one) in Step::ALL.into_iter().enumerate() {
        let y = 122 + i as i32 * 60;
        let done = i < step.at() || (one == Step::Folder && app.game.starts() && step != one);
        let now = one == step;
        let colour = if done { p::GOOD } else if now { p::ACCENT } else { p::LINE };
        if now {
            s.fill(Rect::new(12, y - 8, RAIL - 24, 48), 8, p::RAISED);
        }
        let ring = Rect::new(24, y, 32, 32);
        s.frame(ring, 16, 2, colour);
        let sign = if done { "\u{2713}".to_owned() } else { (i + 1).to_string() };
        s.text(ring, sign, STRONG, Fit::Centre, if colour == p::LINE { p::OFF } else { colour });
        s.text(Rect::new(68, y, RAIL - 84, 32), one.name(), if now { STRONG } else { BODY }, Fit::Left, if done || now { p::TEXT } else { p::OFF });
        if i + 1 < Step::ALL.len() {
            s.fill(Rect::new(39, y + 36, 2, 20), 1, p::LINE);
        }
    }
}

/// What a fact of the PC means for the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Good,
    /// It may not be enough: the advice says what to do.
    Warning,
    Bad,
    /// Still looked at, or only the game's start can tell.
    Open,
    /// Said without a verdict: there is no rule for it.
    Plain,
}

pub(super) struct Fact {
    pub name: &'static str,
    pub found: String,
    pub verdict: Verdict,
    /// What to do about it, in plain words.
    pub advice: Option<String>,
    /// A button that helps.
    pub button: Option<(Id, &'static str)>,
}

const GB: u64 = 1 << 30;

/// What the PC has, against what the game needs.
pub(super) fn facts(app: &App) -> Vec<Fact> {
    let fact = |name, found: String, verdict| Fact { name, found, verdict, advice: None, button: None };
    let mut out = Vec::new();
    let maker = Maker::of_this_build();
    // A name some layer made up can be of any length.
    let short = |card: &String| if card.chars().count() > 44 { format!("{}\u{2026}", card.chars().take(43).collect::<String>().trim_end()) } else { card.clone() };
    out.push(match app.pc.as_ref().map(|pc| pc.card.as_ref().map(short)) {
        None => fact(words::pc_card(), words::pc_looking().to_owned(), Verdict::Open),
        Some(None) => fact(words::pc_card(), words::pc_card_unknown().to_owned(), Verdict::Open),
        Some(Some(card)) => match maker.map(|maker| (maker, maker.made(&card))) {
            Some((maker, Some(false))) => Fact { advice: Some(words::pc_card_other_maker(maker.name())), ..fact(words::pc_card(), card, Verdict::Warning) },
            Some((_, Some(true))) => fact(words::pc_card(), card, Verdict::Good),
            // A name that does not say whose card it is.
            _ => fact(words::pc_card(), card, Verdict::Plain),
        },
    });
    out.push(fact(words::pc_card_features(), words::pc_at_the_start().to_owned(), Verdict::Open));
    if let Some(pc) = &app.pc {
        out.push(if pc.avx2 {
            fact(words::pc_processor(), words::pc_processor_good().to_owned(), Verdict::Good)
        } else {
            Fact { advice: Some(words::pc_processor_old().to_owned()), ..fact(words::pc_processor(), words::pc_processor_bad().to_owned(), Verdict::Bad) }
        });
        if let Some(memory) = pc.memory {
            out.push(fact(words::pc_memory(), words::gigabytes(memory.div_ceil(GB)), Verdict::Plain));
        }
    }
    out.push(match app.room {
        None => fact(words::pc_space(), words::pc_looking().to_owned(), Verdict::Open),
        Some(room) if room.converted => fact(words::pc_space(), words::pc_space_done().to_owned(), Verdict::Good),
        Some(room) => {
            let found = match room.free {
                Some(free) => words::pc_space_found(free / GB, room.needed().div_ceil(GB)),
                None => words::pc_space_unknown(room.needed().div_ceil(GB)),
            };
            if room.is_short() {
                let missing = room.needed().saturating_sub(room.free.unwrap_or(0)).div_ceil(GB);
                let usable = app.folder_locked(Folder::Cache).is_none();
                Fact {
                    advice: Some(words::pc_space_short(missing)),
                    button: usable.then_some((Id::Pick(Folder::Cache), words::pc_space_button())),
                    ..fact(words::pc_space(), found, Verdict::Warning)
                }
            } else {
                fact(words::pc_space(), found, if room.free.is_some() { Verdict::Good } else { Verdict::Open })
            }
        }
    });
    out
}

fn head(step: Step, s: &mut Scene, area: Rect, intro: &str) -> i32 {
    s.text(Rect::new(area.x, area.y, area.w, 20), words::guide_step_of(step.at() + 1, Step::ALL.len()), STRONG, Fit::Left, p::ACCENT);
    // VINT, 2026-12-30. Use the shared high-DPI heading height.
    s.text(Rect::new(area.x, area.y + 22, area.w, super::scene::HEAD_HEIGHT), step.name(), HEAD, Fit::Left, p::TEXT);
    s.text(Rect::new(area.x, area.y + 64, area.w, 38), intro, BODY, Fit::Wrap, p::DIM);
    area.y + 112
}

/// Back, the way out of the guide, and the step's large button.
fn foot(step: Step, app: &App, s: &mut Scene, area: Rect, label: &str) {
    let y = area.bottom() - 52;
    let mut x = area.x;
    if step.before().is_some() {
        s.button(Id::Back, Rect::new(x, y + 8, 110, 36), words::button_back(), Button::Plain, true, true);
        x += 122;
    }
    s.button(Id::SkipGuide, Rect::new(x, y + 8, 150, 36), words::guide_skip(), Button::Plain, true, true);
    s.button(Id::Next, Rect::new(area.right() - 260, y, 260, 52), label, Button::Main, goes_on(step, app), true);
}

/// The step in hand.
pub(super) fn build(step: Step, app: &App, s: &mut Scene, area: Rect) {
    if let Some(session) = &app.preparing {
        let top = head(Step::Prepare, s, area, words::guide_prepare_running());
        let at = session.at();
        let view = Preparing { at: at.as_ref(), stopping: session.stopping(), skipped: session.skipped() };
        let rest = Rect::new(area.x, top, area.w, area.bottom() - top);
        return page_prepare::build(&view, s, rest);
    }
    match step {
        Step::Folder => {
            let top = head(step, s, area, words::guide_folder_intro());
            let card = Rect::new(area.x, top, area.w, 168);
            s.card(card);
            let (x, w) = (card.x + 16, card.w - 32);
            folder_field(app, s, Rect::new(x, card.y + 16, w, 34));
            folder_state(app, s, Rect::new(x, card.y + 60, w, 24));
            let locked = app.folder_locked(Folder::Game);
            let text = locked.map_or_else(|| app.game.detail(), |why| words::locked_then(&why, &app.game.detail()));
            s.text(Rect::new(x, card.y + 90, w, 38), text, BODY, Fit::Wrap, p::DIM);
            s.text(Rect::new(x, card.y + 136, w, 20), words::guide_folder_drop(), super::scene::SMALL, Fit::Left, p::OFF);
            foot(step, app, s, area, words::button_next());
        }
        Step::Pc => {
            let top = head(step, s, area, words::guide_pc_intro());
            let facts = facts(app);
            let card = Rect::new(area.x, top, area.w, facts.len() as i32 * 42 + 12);
            s.card(card);
            for (i, fact) in facts.iter().enumerate() {
                let row = Rect::new(card.x + 16, card.y + 6 + i as i32 * 42, card.w - 32, 42);
                if i > 0 {
                    s.fill(Rect::new(row.x, row.y, row.w, 1), 0, p::RAISED);
                }
                let colour = match fact.verdict {
                    Verdict::Good => p::GOOD,
                    Verdict::Warning => p::WARNING,
                    Verdict::Bad => p::ERROR,
                    Verdict::Open | Verdict::Plain => p::DIM,
                };
                let name = Rect::new(row.x, row.y + 9, 300, 24);
                if fact.verdict == Verdict::Plain {
                    s.text(Rect::new(name.x + 26, name.y, name.w - 26, name.h), fact.name, STRONG, Fit::Left, p::TEXT);
                } else {
                    s.state(name, fact.name, colour);
                }
                let ink = if matches!(fact.verdict, Verdict::Open | Verdict::Plain) { p::DIM } else { colour };
                s.text(Rect::new(row.x + 312, row.y + 9, row.w - 312, 24), fact.found.as_str(), BODY, Fit::Right, ink);
            }
            // The first thing that needs doing, in words.
            if let Some(fact) = facts.iter().find(|f| f.advice.is_some()) {
                let note = Rect::new(area.x, card.bottom() + 12, area.w, 74);
                let colour = if fact.verdict == Verdict::Bad { p::ERROR } else { p::WARNING };
                s.card(note);
                s.frame(note, 8, 1, colour);
                let wide = if fact.button.is_some() { 230 } else { 0 };
                s.text(Rect::new(note.x + 16, note.y + 10, note.w - 32 - wide, 54), fact.advice.clone().unwrap_or_default(), BODY, Fit::Wrap, p::TEXT);
                if let Some((id, label)) = fact.button {
                    s.button(id, Rect::new(note.right() - 226, note.y + 20, 210, 34), label, Button::Plain, true, true);
                }
            }
            foot(step, app, s, area, words::button_next());
        }
        Step::Prepare => {
            let top = head(step, s, area, words::guide_prepare_intro());
            let mut y = top;
            if let Some(message) = page_play::message(app) {
                alert(s, Rect::new(area.x, y, area.w, 118), &message);
                y += 130;
            }
            let lines = [words::guide_prepare_files(), words::guide_prepare_shaders(), words::guide_prepare_once(), words::guide_prepare_stop()];
            let card = Rect::new(area.x, y, area.w, lines.len() as i32 * 34 + 20);
            s.card(card);
            for (i, line) in lines.into_iter().enumerate() {
                let row = Rect::new(card.x + 16, card.y + 10 + i as i32 * 34, card.w - 32, 34);
                s.fill(Rect::new(row.x + 6, row.y + 14, 6, 6), 3, p::ACCENT);
                s.text(Rect::new(row.x + 26, row.y, row.w - 26, 34), line, BODY, Fit::Left, p::TEXT);
            }
            if let Some(why) = app.blocked() {
                s.state(Rect::new(area.x, card.bottom() + 12, area.w, 24), &why, p::WARNING);
            }
            foot(step, app, s, area, words::guide_prepare_button());
        }
    }
}

#[cfg(test)]
mod tests;
