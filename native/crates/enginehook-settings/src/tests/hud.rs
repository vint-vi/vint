// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The counter's sizes on every output, its corner, and the notices beside it.

use super::*;

/// Letters of one width a font: what a line measures without a font.
fn measure(font: Font, text: &str) -> f32 {
    let one = match font {
        Font::Small => 6.0,
        Font::Body => 7.0,
        Font::Strong => 7.5,
        Font::Title => 8.0,
    };
    one * text.chars().count() as f32
}

const P1080: (u32, u32) = (1920, 1080);

fn hud(corner: Corner, notices: &[Notice]) -> Hud<'_> {
    Hud { corner, size: Size::Medium, notices, panel: None }
}

fn laid(hud: &Hud<'_>, output: (u32, u32), windows: f32) -> (Laid, Vec<Shape>) {
    let mut shapes = Vec::new();
    let laid = build(hud, output, windows, &mut Kept::default(), &mut measure, &mut shapes).expect("something to draw");
    (laid, shapes)
}

/// The plates of a picture: every edge fill, in pixels of the output.
fn plates(laid: &Laid, shapes: &[Shape]) -> Vec<(f32, f32, f32, f32)> {
    let k = laid.scale;
    shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Fill { area, tone: Tone::Plate, .. } => {
                Some((laid.at.0 as f32 + area.x * k, laid.at.1 as f32 + area.y * k, area.w * k, area.h * k))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_sizes_follow_the_outputs_height() {
    // Figures and plate, small / medium / large.
    let table = [
        ((1280, 720), [(12, 22), (14, 25), (18, 34)]),
        ((1920, 1080), [(14, 25), (18, 34), (24, 45)]),
        ((2560, 1440), [(18, 34), (24, 45), (32, 60)]),
        ((3440, 1440), [(18, 34), (24, 45), (32, 60)]),
        ((3840, 2160), [(27, 50), (36, 67), (48, 90)]),
    ];
    for (output, wanted) in table {
        for (size, wanted) in Size::ALL.into_iter().zip(wanted) {
            assert_eq!(heights(output, 1.0, size), wanted, "{output:?} {size:?}");
        }
    }
    // The same share of the height everywhere from 1080 pixels up.
    for size in Size::ALL {
        let share = |output: (u32, u32)| heights(output, 1.0, size).1 as f32 / output.1 as f32;
        for output in [(2560, 1440), (3440, 1440), (3840, 2160), (5120, 2880)] {
            assert!((share(output) - share(P1080)).abs() < 0.001, "{output:?} {size:?}");
        }
        assert!(share(P1080) < 0.045, "{size:?}: never the 44 pixels of 1080 it was");
    }
}

#[test]
fn the_windows_scale_only_keeps_a_small_picture_readable() {
    // A full screen at 150 %: a little larger, not one and a half times.
    assert_eq!(heights(P1080, 1.5, Size::Medium), (20, 38));
    // On a 4K screen at 150 % the height already asks for more.
    assert_eq!(heights((3840, 2160), 1.5, Size::Medium), heights((3840, 2160), 1.0, Size::Medium));
    // A small window on that screen is not drawn for a tiny output.
    assert_eq!(heights((1280, 720), 1.5, Size::Small), (15, 28));
    // Never under 12 pixels.
    assert_eq!(heights((640, 360), 1.0, Size::Small).0, 12);
}

#[test]
fn notices_centre_or_clear_the_panel_in_all_corners() {
    let notices = [Notice::Loading { seconds: 3 }, Notice::Pipelines { done: 1, total: 10, known: 4, waits: None }, Notice::Recording { seconds: 1 }, Notice::NotSaved];
    for corner in Corner::ALL {
        for panel in [None, Some((348, 300)), Some((418, 929))] {
            let (laid, shapes) = laid(&Hud { panel, ..hud(corner, &notices) }, P1080, 1.0);
            let all = plates(&laid, &shapes);
            assert_eq!(all.len(), notices.len());
            assert_eq!(laid.at.1, 16);
            assert!((laid.at.0 * 2 + laid.size.0 as u32).abs_diff(P1080.0) <= 1);
            for (i, &(x, y, w, h)) in all.iter().enumerate() {
                assert!(x >= 0.0 && y >= 0.0 && x + w <= 1920.0 && y + h <= 1080.0);
                assert!(all.iter().skip(i + 1).all(|b| y + h <= b.1));
                if let Some(size) = panel {
                    let at = place(corner, P1080, size, 16, (0, 0));
                    assert!(x >= (at.0 + size.0) as f32 || x + w <= at.0 as f32);
                }
            }
        }
        let panel = (400, 680);
        let output = (1024, 720);
        let (laid, _) = laid(&Hud { panel: Some(panel), ..hud(corner, &notices) }, output, 1.0);
        let at = place(corner, output, panel, margin(output, 1.0), (0, 0));
        assert!(laid.at.0 >= at.0 + panel.0 || laid.at.0 + laid.size.0 as u32 <= at.0);
    }
}

#[test]
fn progress_uses_only_a_known_total() {
    let bar = |done, total| {
        let notices = [Notice::Pipelines { done, total, known: 1000, waits: None }];
        let (_, shapes) = laid(&hud(Corner::TopLeft, &notices), P1080, 1.0);
        let mut width = 0.0;
        for shape in shapes {
            match shape {
                Shape::Fill { area, tone: Tone::Rule, .. } => width = area.w,
                Shape::Fill { area, tone: Tone::Accent, .. } if area.h == 4.0 => return Some(area.w / width),
                _ => {}
            }
        }
        None
    };
    assert_eq!(bar(0, 0), None);
    assert_eq!(bar(0, 100), None);
    assert!((bar(25, 100).unwrap() - 0.25).abs() < 0.01);
    assert!((bar(25, 200).unwrap() - 0.125).abs() < 0.01);
    assert_eq!(bar(100, 100), Some(1.0));
    assert_eq!(bar(120, 100), Some(1.0));
}

#[test]
fn a_waiting_menu_is_one_more_line_of_the_same_panel_and_names_one_device() {
    let texts = |waits| {
        let notices = [Notice::Pipelines { done: 3, total: 40, known: 11, waits }];
        let (laid, shapes) = laid(&hud(Corner::TopLeft, &notices), P1080, 1.0);
        assert_eq!(plates(&laid, &shapes).len(), 1);
        let texts: Vec<String> = shapes.iter().filter_map(|s| if let Shape::Text { text, .. } = s { Some(text.to_string()) } else { None }).collect();
        (laid.size, texts)
    };
    let (plain, _) = texts(None);
    for (hints, key) in [(Hints::Keyboard, "Backspace"), (Hints::Xbox, "B"), (Hints::PlayStation, "Circle")] {
        let (size, said) = texts(Some(hints));
        assert_eq!(size.0, plain.0, "the panel keeps its width");
        assert!(size.1 > plain.1);
        assert_eq!(said[4..], ["Input resumes when preparation finishes.", key, "hold to skip"]);
    }
}

#[test]
fn a_notices_room_only_grows_while_it_is_up() {
    let mut kept = Kept::default();
    let mut shapes = Vec::new();
    let wide = |seconds: u32, kept: &mut Kept| {
        let notices = [Notice::Loading { seconds }];
        build(&hud(Corner::TopLeft, &notices), P1080, 1.0, kept, &mut measure, &mut Vec::new()).expect("a notice").size.0
    };
    let long = wide(12_345, &mut kept);
    assert_eq!(wide(12_299, &mut kept), long, "another figure of the same length");
    assert_eq!(wide(999, &mut kept), long, "a shorter one keeps the room");
    assert_eq!(wide(7, &mut kept), long);
    // Gone and back: the room is taken anew.
    assert!(build(&hud(Corner::TopLeft, &[]), P1080, 1.0, &mut kept, &mut measure, &mut shapes).is_none());
    assert!(wide(7, &mut kept) < long);
}

#[test]
fn a_long_name_does_not_grow_past_the_widest_plate() {
    let notices = [Notice::Saved("frames-2026-12-28-15-04-11-a-very-long-name-that-goes-on-and-on-and-on-and-on-for-ever.csv".into())];
    let (laid, shapes) = laid(&hud(Corner::TopLeft, &notices), P1080, 1.0);
    assert!(laid.size.0 as f32 <= (WIDEST * laid.scale).round(), "{:?}", laid.size);
    let Some(Shape::Text { most, .. }) = shapes.last() else { panic!("the name is drawn last") };
    assert!(*most < WIDEST);
}

#[test]
fn the_notices_say_it_shortly() {
    let said = |notice: Notice| {
        let (label, value) = notice.words();
        format!("{label}|{value}")
    };
    assert_eq!(said(Notice::Pipelines { done: 754, total: 2038, known: 78, waits: None }), "Preparing pipelines|754 / 2038");
    assert_eq!(said(Notice::Loading { seconds: 3 }), "Loading|3 s");
    assert_eq!(said(Notice::Recording { seconds: 102 }), "Recording frames|1:42");
    assert_eq!(said(Notice::Saved("a.csv".into())), "Frame log saved|a.csv");
    assert_eq!(said(Notice::NotSaved), "Frame log not written: the log says why|");
}

#[test]
fn nothing_to_say_is_no_picture() {
    let mut shapes = vec![Shape::Clip(None)];
    assert!(build(&hud(Corner::TopLeft, &[]), P1080, 1.0, &mut Kept::default(), &mut measure, &mut shapes).is_none());
    assert!(shapes.is_empty());
    // The detailed panel alone is not ours to draw.
    let hud = Hud { panel: Some((316, 702)), ..hud(Corner::TopLeft, &[]) };
    assert!(build(&hud, P1080, 1.0, &mut Kept::default(), &mut measure, &mut shapes).is_none());
}

#[test]
fn the_keys_of_the_file_read_back() {
    for corner in Corner::ALL {
        assert_eq!(Corner::from_index(corner.index()), corner);
    }
    for size in Size::ALL {
        assert_eq!(Size::from_index(size.index()), size);
    }
    assert_eq!([1, 2, 3].map(Size::of_scale), Size::ALL);
}
