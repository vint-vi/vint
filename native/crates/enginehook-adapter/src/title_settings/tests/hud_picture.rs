// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The counter and the notices with the real font: every text fits in the tested
//! languages, a picture is drawn again only when it changed, and the pictures
//! over a light and a dark scene, written as PNG files to be looked at.

use enginehook_d3d12::overlay::hud::Drawn;
use enginehook_d3d12::overlay::panel::canvas::{Canvas, Ink};
use enginehook_settings::hud::{Corner, Hud, Notice, Size};
use enginehook_settings::menu_view::{Hints, Shape};
use enginehook_text::Lang;

use super::super::menu_picture::{face, fitted};
use super::{State, panel_size, picture};

const LANGUAGES: [Lang; 7] = [Lang::En, Lang::It, Lang::Fr, Lang::De, Lang::Es, Lang::PtBr, Lang::Tr];

fn every_notice() -> Vec<Notice> {
    vec![
        Notice::Loading { seconds: 12 },
        Notice::Pipelines { done: 123_456, total: 200_000, known: 102_411, waits: None },
        Notice::Recording { seconds: 754 },
        Notice::Saved("enginehook-frames-20261228-153012.csv".into()),
        Notice::NotSaved,
    ]
}

#[test]
fn every_notice_fits_in_the_tested_languages() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    let mut notices = every_notice();
    for hints in [Hints::Keyboard, Hints::Xbox, Hints::PlayStation] {
        notices.push(Notice::Pipelines { done: 754, total: 2038, known: 742, waits: Some(hints) });
    }
    let mut wrong = Vec::new();
    for lang in LANGUAGES {
        for (output, windows) in [((1280, 720), 1.0), ((1920, 1080), 1.0), ((1920, 1080), 1.5), ((3840, 2160), 1.0)] {
            for size in Size::ALL {
                let mut state = State::default();
                let hud = Hud { corner: Corner::TopRight, size, notices: &notices, panel: None };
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
fn pipeline_count_aligns_with_the_caption() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().unwrap());
    let mut state = State::default();
    for (output, windows) in [((1920, 1080), 1.0), ((2560, 1440), 1.25), ((3840, 2160), 1.5)] {
        for size in Size::ALL {
            let hud = Hud { corner: Corner::TopLeft, size, notices: &[Notice::Pipelines { done: 20_505, total: 93_577, known: 700, waits: None }], panel: None };
            enginehook_text::in_language(Lang::En, || picture(&mut state, &mut canvas, &mut ink, &hud, (output, windows), true));
            let texts: Vec<_> = state.shown.iter().filter_map(|s| match s {
                Shape::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            }).collect();
            assert_eq!(texts, ["Preparing pipelines", "20505 / 93577", "Known pipelines", "700"]);
            // Check visible ink on either side of both rows, excluding the meter.
            let split = canvas.width / 2;
            let bounds = |rows: std::ops::Range<usize>, columns: std::ops::Range<usize>| {
                let mut ink = rows.filter(|r| {
                    let row = &canvas.pixels[r * canvas.width..(r + 1) * canvas.width];
                    row[columns.clone()].iter().any(|p| p & 255 > 150)
                });
                let top = ink.next().expect("visible text");
                (top, ink.next_back().unwrap_or(top))
            };
            for rows in [0..(37.0 * state.scale).round() as usize, (44.0 * state.scale).round() as usize..canvas.height] {
                let (top, bottom) = bounds(rows.clone(), 0..split);
                let (a, b) = bounds(rows, split..canvas.width);
                assert!(top.abs_diff(a) <= 1 && bottom.abs_diff(b) <= 1, "{output:?} {size:?}: {top}..{bottom} vs {a}..{b}");
            }
        }
    }
}

#[test]
fn a_picture_is_drawn_again_only_when_it_changed() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    let mut state = State::default();
    let at = ((1920, 1080), 1.0);
    let notices = [Notice::Loading { seconds: 4 }];
    let hud = Hud { corner: Corner::TopLeft, size: Size::Medium, notices: &notices, panel: None };
    let Drawn::New((x, y)) = picture(&mut state, &mut canvas, &mut ink, &hud, at, false) else { panic!("a notice") };
    assert!((x * 2 + canvas.width as u32).abs_diff(1920) <= 1);
    assert_eq!((y, canvas.height), (16, 34));
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &hud, at, false), Drawn::Same);
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &hud, at, true), Drawn::New((x, y)));
    let off = Hud { notices: &[], ..hud };
    assert_eq!(picture(&mut state, &mut canvas, &mut ink, &off, at, false), Drawn::Nothing);
    assert!(matches!(picture(&mut state, &mut canvas, &mut ink, &hud, at, false), Drawn::New(_)));
}

#[test]
fn the_notice_has_a_square_backing_and_a_leading_status_stripe() {
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().unwrap());
    let mut state = State::default();
    let hud = Hud { corner: Corner::TopLeft, size: Size::Large, notices: &[Notice::NotSaved], panel: None };
    picture(&mut state, &mut canvas, &mut ink, &hud, ((1920, 1080), 1.0), false);
    assert_eq!(canvas.pixels[0] >> 24, 255);
    assert!((202..=205).contains(&(canvas.pixels[canvas.width - 1] >> 24)));
    assert!(canvas.pixels.iter().any(|&p| p == 0xffffffff));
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
    let notices = [Notice::Pipelines { done: 754, total: 2038, known: 742, waits: Some(Hints::Keyboard) }, Notice::Recording { seconds: 42 }];
    let outputs = [("1080p", (1920, 1080), 1.0), ("1080p-150", (1920, 1080), 1.5), ("1440p", (2560, 1440), 1.0), ("4k", (3840, 2160), 1.0), ("3440x1440", (3440, 1440), 1.0)];
    for (name, output, windows) in outputs {
        for (i, corner) in Corner::ALL.into_iter().enumerate() {
            let size = Size::ALL[i % 3];
            let light = i < 2;
            let hud = Hud { corner, size, notices: &notices, panel: Some(panel_size(output, windows, size, i % 2 == 0)) };
            let picture = enginehook_contract::screen::png(&screen(&hud, output, windows, light), output.0, output.1);
            let file = format!("counter-{name}-{}-{}-{}.png", corner.key(), size.key(), if light { "light" } else { "dark" });
            std::fs::write(folder.join(file), picture).expect("the picture is written");
        }
    }
    // Beside the detailed panel, which is not drawn here: only its room is kept.
    let hud = Hud { corner: Corner::TopLeft, size: Size::Medium, notices: &notices, panel: Some(panel_size((1920, 1080), 1.0, Size::Medium, false)) };
    let picture = enginehook_contract::screen::png(&screen(&hud, (1920, 1080), 1.0, false), 1920, 1080);
    std::fs::write(folder.join("notices-after-the-panel-1080p.png"), picture).expect("the picture is written");
    println!("pictures: {}", folder.display());
}

#[test]
fn both_modes_honour_all_three_sizes_even_with_large_desktop_text() {
    for output in [(1280, 720), (1920, 1080), (3440, 1440), (3840, 2160)] {
        for windows in [1.0, 1.5, 2.0] {
            let sizes = Size::ALL.map(|size| panel_size(output, windows, size, false));
            assert!(sizes[0].0 < sizes[1].0 && sizes[1].0 < sizes[2].0);
            for (size, expanded) in Size::ALL.into_iter().zip(sizes) {
                let compact = panel_size(output, windows, size, true);
                assert_eq!(compact.0, expanded.0);
                assert!(compact.1 < expanded.1 && expanded.1 < output.1);
            }
        }
    }
}
