//! The counter and the notices with the real font: every text fits in the six
//! languages, a picture is drawn again only when it changed, and the pictures
//! over a light and a dark scene, written as PNG files to be looked at.

use enginehook_d3d12::overlay::hud::Drawn;
use enginehook_d3d12::overlay::panel::canvas::{Canvas, Ink};
use enginehook_settings::hud::{Corner, Hud, Level, Notice, Rates, Size};
use enginehook_settings::menu_view::Shape;
use enginehook_text::Lang;

use super::super::menu_picture::{face, fitted};
use super::{State, panel_size, picture};

const LANGUAGES: [Lang; 6] = [Lang::En, Lang::It, Lang::Fr, Lang::De, Lang::Es, Lang::PtBr];

fn every_notice() -> Vec<Notice> {
    vec![
        Notice::Loading { seconds: 12 },
        Notice::Compiling { left: 12_345, of: 20_000 },
        Notice::Pipelines { making: 12 },
        Notice::Ready,
        Notice::Recording { seconds: 754 },
        Notice::Saved("enginehook-frames-20261228-153012.csv".into()),
        Notice::NotSaved,
    ]
}

fn rates() -> Rates {
    Rates { ms: Some(1000.0 / 142.0), low: Some(118.0) }
}

#[test]
fn every_text_fits_in_the_six_languages() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    let notices = every_notice();
    let mut wrong = Vec::new();
    for lang in LANGUAGES {
        for (output, windows) in [((1280, 720), 1.0), ((1920, 1080), 1.0), ((1920, 1080), 1.5), ((3840, 2160), 1.0)] {
            for size in Size::ALL {
                let mut state = State::default();
                let hud = Hud { corner: Corner::TopRight, size, counter: Some((Level::Details, rates())), notices: &notices, panel: None };
                let drawn = enginehook_text::in_language(lang, || picture(&mut state, &mut canvas, &mut ink, &hud, (output, windows), false));
                assert!(matches!(drawn, Drawn::New(_)));
                let k = state.scale;
                for shape in &state.shown {
                    let Shape::Text { most, font, text, .. } = shape else { continue };
                    // The file's name is the one text that may be cut.
                    if text.ends_with(".csv") {
                        continue;
                    }
                    let (drawn_at, cut) = fitted(&mut ink, face(*font, k), text, most * k);
                    if cut.is_some() || drawn_at != face(*font, k) {
                        wrong.push(format!("{lang:?} {output:?} {size:?}: {text}"));
                    }
                }
                assert!(canvas.width <= output.0 as usize && canvas.height <= output.1 as usize, "{lang:?} {output:?} {size:?}");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_picture_is_drawn_again_only_when_it_changed() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    let mut state = State::default();
    let at = ((1920, 1080), 1.0);
    let hud = |ms: f32| Hud { corner: Corner::TopLeft, size: Size::Medium, counter: Some((Level::Fps, Rates { ms: Some(ms), low: None })), notices: &[], panel: None };
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &hud(7.0), at, false), Drawn::New((16, 16)));
    assert_eq!((canvas.width, canvas.height), (state.laid.unwrap().size.0, 34));
    // The same whole number of frames a second: nothing to do.
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &hud(7.01), at, false), Drawn::Same);
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &hud(7.01), at, true), Drawn::New((16, 16)), "it did not reach the screen");
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &hud(8.0), at, false), Drawn::New((16, 16)));
    // Another corner is another place for the same shapes.
    let right = Hud { corner: Corner::BottomRight, ..hud(8.0) };
    let Drawn::New((x, y)) = picture(&mut state, &mut canvas, &mut ink, &right, at, false) else { panic!("moved") };
    assert_eq!((x as usize + canvas.width, y as usize + canvas.height), (1920 - 16, 1080 - 16));
    // Nothing to show, and then the same again: drawn, since nothing is up.
    let off = Hud { counter: None, ..hud(8.0) };
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &off, at, false), Drawn::Nothing);
    assert!(matches!(picture(&mut state, &mut canvas, &mut ink, &right, at, false), Drawn::New(_)));
}

#[test]
fn the_plate_is_dark_under_light_letters() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    let mut state = State::default();
    let hud = Hud { corner: Corner::TopLeft, size: Size::Large, counter: Some((Level::Details, rates())), notices: &[], panel: None };
    picture(&mut state, &mut canvas, &mut ink, &hud, ((1920, 1080), 1.0), false);
    // Premultiplied: over white snow a pixel shows as its colour plus what it
    // lets through.
    let on_white = |pixel: u32| {
        let keep = 255 - (pixel >> 24);
        let part = |shift: u32| ((pixel >> shift & 0xFF) + keep).min(255) as f32 / 255.0;
        0.2126 * part(0) + 0.7152 * part(8) + 0.0722 * part(16)
    };
    let middle = canvas.pixels[canvas.height / 2 * canvas.width + 3];
    assert!(on_white(middle) < 0.30, "the plate's ground on white: {}", on_white(middle));
    let brightest = canvas.pixels.iter().map(|p| on_white(*p)).fold(0.0, f32::max);
    assert!(brightest > 0.85, "letters: {brightest}");
    assert_eq!(canvas.pixels[0], 0, "nothing outside the rounded corner");
}

/// The counter and the notices over a scene of `output`: a bright sky and
/// snow, or a night.
fn screen(hud: &Hud<'_>, output: (u32, u32), windows: f32, light: bool) -> Vec<u8> {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    let mut state = State::default();
    let Drawn::New(at) = picture(&mut state, &mut canvas, &mut ink, hud, (output, windows), false) else { panic!("a picture") };
    let (w, h) = (output.0 as usize, output.1 as usize);
    let at = (at.0 as usize, at.1 as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let band = ((u * 9.0 + v * 14.0).sin() * 0.5 + 0.5) * 0.12;
            let below = if light { [0.86 + band, 0.90 + band, 0.97 + band * 0.3] } else { [0.02 + band * 0.3, 0.03 + band * 0.3, 0.07 + band * 0.5] };
            let inside = x >= at.0 && y >= at.1 && x - at.0 < canvas.width && y - at.1 < canvas.height;
            let over = if inside { canvas.pixels[(y - at.1) * canvas.width + x - at.0] } else { 0 };
            let keep = 255 - (over >> 24);
            for (i, part) in below.into_iter().enumerate() {
                let below = (part.min(1.0) * 255.0) as u32;
                out.push(((over >> (8 * i) & 0xFF) + below * keep / 255).min(255) as u8);
            }
            out.push(0xFF);
        }
    }
    out
}

/// Every level, size and corner at the usual outputs, left in the system's
/// folder for temporary files (`--nocapture` says where).
#[test]
fn the_pictures_are_drawn() {
    let folder = std::env::temp_dir().join("enginehook-counter");
    std::fs::create_dir_all(&folder).expect("a folder");
    let notices = [Notice::Compiling { left: 1284, of: 2038 }, Notice::Recording { seconds: 42 }];
    let outputs = [("1080p", (1920, 1080), 1.0), ("1080p-150", (1920, 1080), 1.5), ("1440p", (2560, 1440), 1.0), ("4k", (3840, 2160), 1.0), ("3440x1440", (3440, 1440), 1.0)];
    for (name, output, windows) in outputs {
        for (i, corner) in Corner::ALL.into_iter().enumerate() {
            let (size, level) = (Size::ALL[i % 3], if i % 2 == 0 { Level::Details } else { Level::Fps });
            let light = i < 2;
            let hud = Hud { corner, size, counter: Some((level, rates())), notices: &notices, panel: None };
            let picture = enginehook_contract::screen::png(&screen(&hud, output, windows, light), output.0, output.1);
            let file = format!("counter-{name}-{}-{}-{}.png", corner.key(), size.key(), if light { "light" } else { "dark" });
            std::fs::write(folder.join(file), picture).expect("the picture is written");
        }
    }
    // Beside the detailed panel, which is not drawn here: only its room is kept.
    let hud = Hud { corner: Corner::TopLeft, size: Size::Medium, counter: None, notices: &notices, panel: Some(panel_size((1920, 1080), 1.0, Size::Medium)) };
    let picture = enginehook_contract::screen::png(&screen(&hud, (1920, 1080), 1.0, false), 1920, 1080);
    std::fs::write(folder.join("notices-after-the-panel-1080p.png"), picture).expect("the picture is written");
    println!("pictures: {}", folder.display());
}
