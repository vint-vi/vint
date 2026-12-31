// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The settings menu drawn: the shapes of `enginehook_settings::menu_view` in
//! the performance panel's colours and letters. Runs on the backend's menu
//! worker, once for each change.

use std::cell::RefCell;

use enginehook_d3d12::overlay::panel::canvas::{Area, Canvas, Face, Ink, Paint};
use enginehook_d3d12::overlay::panel::draw::{BAD, BODY, DIM, FOCUS_EDGE, NOW, RULE, SMALL, TEXT, TITLE, VALUE, WARN, accent, focus_band, ground};
use enginehook_settings::hub;
use enginehook_settings::menu_view::{Align, Font, Scene, Shape, Tone};

fn paint(tone: Tone, focused: bool) -> Paint {
    let share = |paint: Paint, share| Paint(paint.0, share);
    if focused {
        return match tone {
            Tone::Warn | Tone::Bad => Paint(0x89_29_37, 1.0),
            Tone::Off | Tone::Dim => Paint(0x51_50_68, 1.0),
            Tone::Now => Paint(0x14_65_4B, 1.0),
            Tone::Pause => Paint(0x83_4A_23, 1.0),
            Tone::Chosen => accent(),
            Tone::SwitchOn => ground(),
            Tone::OnPaper | Tone::Knob => TEXT,
            Tone::SwitchOff => Paint(0x75_70_88, 1.0),
            Tone::Field => Paint(0xE9_E9_E9, 1.0),
            Tone::Over => share(ground(), 0.16),
            Tone::Raised => Paint(0xCF_CF_CF, 1.0),
            Tone::WarnGround => share(BAD, 0.23),
            _ => ground(),
        };
    }
    match tone {
        Tone::Tab => share(TEXT, 0.10),
        Tone::ActiveTab | Tone::Focus => TEXT,
        Tone::OnPaper => ground(),
        Tone::Ground | Tone::Plate => share(ground(), hub::overlay_opacity()),
        Tone::Rule => RULE,
        Tone::Raised => share(TEXT, 0.09),
        Tone::Field => share(ground(), 0.84),
        Tone::Rail => share(ground(), 0.68),
        Tone::SwitchOn => accent(),
        Tone::SwitchOff => Paint(0x68_66_7C, 1.0),
        Tone::Knob => TEXT,
        Tone::Over => share(TEXT, 0.15),
        Tone::Thumb => share(TEXT, 0.25),
        Tone::Text => TEXT,
        Tone::Dim => DIM,
        Tone::Off => Paint(0x8C_95_A4, 1.0),
        Tone::Accent => accent(),
        Tone::Chosen => share(accent(), 0.20),
        Tone::Warn => WARN,
        Tone::WarnGround => share(WARN, 0.12),
        Tone::Now => NOW,
        Tone::Pause => WARN,
        Tone::Bad => BAD,
    }
}

pub(super) fn face(font: Font, k: f32) -> Face {
    let (size, strong) = match font {
        Font::Small => SMALL,
        Font::Body => BODY,
        Font::Strong => VALUE,
        Font::Title => (TITLE.0 * 1.2, false),
    };
    Face { px: (size * k).round().max(1.0) as u16, strong, display: font == Font::Title }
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
    let mut focus: Option<enginehook_settings::menu_view::Area> = None;
    for shape in shapes {
        match shape {
            Shape::Clip(rows) => canvas.clip(rows.map(|(from, to)| ((from * k).round() as usize, (to * k).round() as usize))),
            Shape::Fill { area, radius, tone } => {
                // Edges on whole pixels, and no line thinner than one.
                let (x, y) = ((area.x * k).round(), (area.y * k).round());
                let far = |from: f32, own: f32| ((from + own) * k).round();
                let (w, h) = ((far(area.x, area.w) - x).max(1.0), (far(area.y, area.h) - y).max(1.0));
                if *tone == Tone::Focus {
                    focus = Some(*area);
                    let edge = k.ceil().min(w / 2.).min(h / 2.);
                    canvas.fill(Area { x, y, w, h }, 0., FOCUS_EDGE);
                    let start = (w * 0.78).floor();
                    let (y, h) = (y + edge, h - edge * 2.);
                    canvas.fill(Area { x: x + edge, y, w: start - edge, h }, 0., TEXT);
                    for column in start as usize..(w - edge) as usize {
                        let area = Area { x: x + column as f32, y, w: 1., h };
                        canvas.fill(area, 0., focus_band(column as f32 / w));
                    }
                } else if matches!(tone, Tone::Tab | Tone::ActiveTab) {
                    // Lean only the shape. Keep the label and mouse hit area upright.
                    let lean = (h * 0.125).round();
                    for row in 0..h as usize {
                        let offset = lean * (1.0 - row as f32 / h);
                        let band = Area { x: x + offset, y: y + row as f32, w: w - lean, h: 1.0 };
                        canvas.fill(band, 0.0, paint(*tone, false));
                    }
                } else {
                    let focused = focus.is_some_and(|r| r.holds((area.x + area.w * 0.5, area.y + area.h * 0.5)));
                    canvas.fill(Area { x, y, w, h }, radius * k, paint(*tone, focused));
                }
            }
            Shape::Text { x, y, align, most, font, tone, text } => {
                let focused = focus.is_some_and(|r| r.holds((*x, *y)));
                let (face, short) = fitted(ink, face(*font, k), text, most * k);
                let text = short.as_deref().unwrap_or(text);
                let x = match align {
                    Align::Left => x * k,
                    Align::Centre => x * k - ink.width(face, text) / 2.0,
                    Align::Right => x * k - ink.width(face, text),
                };
                canvas.text(ink, face, x, y * k, text, paint(*tone, focused));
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
