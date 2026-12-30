//! The settings menu drawn: the shapes of `enginehook_settings::menu_view` in
//! the performance panel's colours and letters. Runs on the backend's menu
//! worker, once for each change.

use std::cell::RefCell;

use enginehook_d3d12::overlay::panel::canvas::{Area, Canvas, Face, Ink, Paint};
use enginehook_d3d12::overlay::panel::draw::{ACCENT, BAD, BODY, DIM, EDGE, GROUND, RULE, SMALL, TEXT, TITLE, VALUE, WARN};
use enginehook_settings::hub;
use enginehook_settings::menu_view::{Align, Font, Scene, Shape, Tone};

fn paint(tone: Tone) -> Paint {
    let share = |paint: Paint, share| Paint(paint.0, share);
    match tone {
        Tone::Edge => EDGE,
        // More of it than behind the panel: small letters all over.
        Tone::Ground => share(GROUND, 0.92),
        Tone::Rule => RULE,
        Tone::Raised => share(TEXT, 0.06),
        Tone::Over => share(TEXT, 0.15),
        Tone::Focus => share(TEXT, 0.08),
        Tone::Thumb => share(TEXT, 0.25),
        Tone::Text => TEXT,
        Tone::Dim => DIM,
        Tone::Off => Paint(0x8C_95_A4, 1.0),
        Tone::Accent => ACCENT,
        Tone::Chosen => share(ACCENT, 0.20),
        Tone::Warn => WARN,
        Tone::WarnGround => share(WARN, 0.12),
        Tone::Now => Paint(0x5B_C8_C0, 1.0),
        Tone::Pause => ACCENT,
        // Less of it than the panel: a few large letters, and the game behind.
        Tone::Plate => share(GROUND, 0.80),
        Tone::Bad => BAD,
    }
}

pub(super) fn face(font: Font, k: f32) -> Face {
    let (size, strong) = match font {
        Font::Small => SMALL,
        Font::Body => BODY,
        Font::Strong => VALUE,
        Font::Title => TITLE,
    };
    Face { px: (size * k).round().max(1.0) as u16, strong }
}

/// The fonts that give the characters the interface font lacks, for the
/// language in use first: Chinese, Japanese and Korean share characters that
/// each draws its own way. The names are those of Windows; under Wine the
/// ones it has in their place answer.
pub(super) fn other_fonts() -> [&'static str; 5] {
    use enginehook_text::Lang;
    const JA: &str = "Yu Gothic UI";
    const KO: &str = "Malgun Gothic";
    const CN: &str = "Microsoft YaHei UI";
    const TW: &str = "Microsoft JhengHei UI";
    // A font Proton ships under this name; on Windows the others answer first.
    const LAST: &str = "MS Gothic";
    match enginehook_text::language() {
        Lang::Ja => [JA, CN, TW, KO, LAST],
        Lang::Ko => [KO, JA, CN, TW, LAST],
        Lang::ZhTw => [TW, CN, JA, KO, LAST],
        _ => [CN, TW, JA, KO, LAST],
    }
}

/// The smallest a line is drawn when it is too long for its place, as a
/// share of its size, before it is cut: translations run longer than English.
const NARROWEST: f32 = 0.82;

/// What of `text` fits in `most` pixels, "..." at its end when cut; `None`:
/// all of it.
fn cut(ink: &mut Ink, face: Face, text: &str, most: f32) -> Option<String> {
    if ink.width(face, text) <= most {
        return None;
    }
    let mut short = text.to_owned();
    while short.pop().is_some() {
        let end = short.trim_end().len();
        short.truncate(end);
        short.push_str("...");
        if ink.width(face, &short) <= most {
            return Some(short);
        }
        short.truncate(end);
    }
    Some(short)
}

/// The size `text` is drawn at in `most` pixels and what of it is drawn: a
/// line a little too long is drawn smaller rather than cut.
pub(super) fn fitted(ink: &mut Ink, mut face: Face, text: &str, most: f32) -> (Face, Option<String>) {
    let wide = ink.width(face, text);
    if wide > most && wide > 0.0 {
        face.px = ((f32::from(face.px) * (most / wide).max(NARROWEST)).floor() as u16).max(1);
    }
    let short = cut(ink, face, text, most);
    (face, short)
}

/// Draws `shapes` over an empty `canvas` of `size` pixels, `k` pixels to a unit.
pub(super) fn draw_shapes(canvas: &mut Canvas, ink: &mut Ink, shapes: &[Shape], size: (usize, usize), k: f32) {
    canvas.start(size.0, size.1);
    for shape in shapes {
        match shape {
            Shape::Clip(rows) => canvas.clip(rows.map(|(from, to)| ((from * k).round() as usize, (to * k).round() as usize))),
            Shape::Fill { area, radius, tone } => {
                // Edges on whole pixels, and no line thinner than one.
                let (x, y) = ((area.x * k).round(), (area.y * k).round());
                let far = |from: f32, own: f32| ((from + own) * k).round();
                let (w, h) = ((far(area.x, area.w) - x).max(1.0), (far(area.y, area.h) - y).max(1.0));
                canvas.fill(Area { x, y, w, h }, radius * k, paint(*tone));
            }
            Shape::Text { x, y, align, most, font, tone, text } => {
                let (face, short) = fitted(ink, face(*font, k), text, most * k);
                let text = short.as_deref().unwrap_or(text);
                let x = match align {
                    Align::Left => x * k,
                    Align::Centre => x * k - ink.width(face, text) / 2.0,
                    Align::Right => x * k - ink.width(face, text),
                };
                canvas.text(ink, face, x, y * k, text, paint(*tone));
            }
        }
    }
    canvas.clip(None);
}

thread_local! {
    /// The worker's shapes, in the memory of the last picture, and the scale
    /// of its letters.
    static SCENE: RefCell<(Scene, f32)> = RefCell::new((Scene::default(), 0.0));
}

/// The open menu's picture and its place in the output.
pub(super) fn draw(canvas: &mut Canvas, ink: &mut Ink, output: (u32, u32), windows: f32) -> Option<(u32, u32)> {
    SCENE.with_borrow_mut(|(scene, scale)| {
        let placed = hub::scene(output, windows, scene)?;
        if placed.scale != *scale {
            *scale = placed.scale;
            ink.clear();
        }
        ink.prefer(&other_fonts());
        draw_shapes(canvas, ink, &scene.shapes, placed.size, placed.scale);
        Some(placed.at)
    })
}

#[cfg(test)]
#[path = "menu_picture_tests.rs"]
mod tests;
