// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The notices drawn: the shapes of
//! `enginehook_settings::hud` in the F10 menu's colours and letters. Runs on
//! the backend's counter worker ([`enginehook_d3d12::overlay::hud`]), a few
//! times a second while something shows; a picture that would be the same as
//! the one on the screen is not drawn again.

use std::cell::RefCell;

use enginehook_d3d12::overlay::hud::{Drawn, Look};
use enginehook_d3d12::overlay::panel::canvas::{Canvas, Ink};
use enginehook_d3d12::overlay::panel::draw as panel;
use enginehook_settings::hub;
use enginehook_settings::hud::{self, Hud, Kept, Laid, Notice, Size};
use enginehook_settings::menu_view::Shape;
use enginehook_settings::model::PerfOverlay;

use super::menu_picture::{draw_shapes, face, other_fonts};

/// What the worker keeps between two pictures.
#[derive(Default)]
struct State {
    notices: Vec<Notice>,
    shapes: Vec<Shape>,
    /// The picture on the screen: its shapes and its place.
    shown: Vec<Shape>,
    laid: Option<Laid>,
    kept: Kept,
    /// The scale the font's glyphs were made for.
    scale: f32,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The detailed panel's size in pixels on this output: its own rule
/// ([`panel::scale`]) for what the player's size asks.
pub(super) fn panel_size(output: (u32, u32), windows: f32, size: Size, compact: bool) -> (u32, u32) {
    let scale = panel::scale(output, hud::panel_scale(output, windows, size));
    let (wide, high) = if compact { panel::compact_extent(scale) } else { panel::extent(scale) };
    (wide as u32, high as u32)
}

/// The notices for this frame and the space occupied by the performance panel.
pub(super) fn draw(canvas: &mut Canvas, ink: &mut Ink, look: &Look) -> Drawn {
    STATE.with_borrow_mut(|state| {
        let (level, corner, size, _) = hub::counter();
        let mut notices = std::mem::take(&mut state.notices);
        super::overlay::notices(look.stalled_ms, &mut notices);
        let hud = Hud {
            corner,
            size,
            notices: &notices,
            panel: level.backed().then(|| panel_size(look.output, look.windows, size, level == PerfOverlay::Compact)),
        };
        let drawn = picture(state, canvas, ink, &hud, (look.output, look.windows), look.again);
        state.notices = notices;
        drawn
    })
}

/// Draws `hud` for `output` on a monitor at `windows` scaling, unless what it
/// would show is on the screen already (`again`: draw it all the same).
fn picture(state: &mut State, canvas: &mut Canvas, ink: &mut Ink, hud: &Hud<'_>, (output, windows): ((u32, u32), f32), again: bool) -> Drawn {
    let k = hud::picture_scale(hud, output, windows);
    if k != state.scale {
        state.scale = k;
        ink.clear();
    }
    ink.prefer(&other_fonts());
    let mut measure = |font, text: &str| ink.width(face(font, k), text) / k;
    let Some(laid) = hud::build(hud, output, windows, &mut state.kept, &mut measure, &mut state.shapes) else {
        state.laid = None;
        return Drawn::Nothing;
    };
    if !again && state.laid == Some(laid) && state.shapes == state.shown {
        return Drawn::Same;
    }
    draw_shapes(canvas, ink, &state.shapes, laid.size, k);
    std::mem::swap(&mut state.shown, &mut state.shapes);
    state.laid = Some(laid);
    Drawn::New(laid.at)
}

#[cfg(test)]
#[path = "tests/hud_picture.rs"]
mod tests;
