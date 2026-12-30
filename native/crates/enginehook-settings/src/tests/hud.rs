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

fn rates(fps: f32) -> Rates {
    Rates { ms: Some(1000.0 / fps), low: Some(fps * 0.8) }
}

fn hud(corner: Corner, level: Option<Level>, notices: &[Notice]) -> Hud<'_> {
    Hud { corner, size: Size::Medium, counter: level.map(|level| (level, rates(142.0))), notices, panel: None }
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
            Shape::Fill { area, tone: Tone::Edge, .. } => {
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
fn the_counter_stands_in_its_corner() {
    for output in [P1080, (2560, 1440), (3440, 1440), (3840, 2160), (1280, 720)] {
        let margin = margin(output, 1.0) as f32;
        for corner in Corner::ALL {
            for level in [Level::Fps, Level::Details] {
                let (laid, shapes) = laid(&hud(corner, Some(level), &[]), output, 1.0);
                let all = plates(&laid, &shapes);
                assert_eq!(all.len(), 1);
                let (x, y, w, h) = all[0];
                let (right, bottom) = (output.0 as f32 - x - w, output.1 as f32 - y - h);
                assert_eq!(if corner.right() { right } else { x }, margin, "{output:?} {corner:?}");
                assert_eq!(if corner.bottom() { bottom } else { y }, margin, "{output:?} {corner:?}");
                assert!(x >= 0.0 && y >= 0.0 && right >= 0.0 && bottom >= 0.0);
                assert_eq!((x.fract(), y.fract(), w.fract(), h.fract()), (0.0, 0.0, 0.0, 0.0), "whole pixels");
            }
        }
    }
}

#[test]
fn a_figure_that_changes_moves_nothing() {
    let shapes_at = |fps: f32, level| {
        let hud = Hud { counter: Some((level, rates(fps))), ..hud(Corner::TopRight, None, &[]) };
        laid(&hud, P1080, 1.0)
    };
    for level in [Level::Fps, Level::Details] {
        let (first, shapes) = shapes_at(12.0, level);
        for fps in [31.4, 99.6, 142.0, 999.0] {
            let (other, others) = shapes_at(fps, level);
            assert_eq!(first, other, "{fps}: the plate keeps its place and size");
            assert_eq!(shapes.len(), others.len());
            for (a, b) in shapes.iter().zip(&others) {
                match (a, b) {
                    (Shape::Text { x, align, .. }, Shape::Text { x: bx, align: b_align, .. }) => assert_eq!((x, align), (bx, b_align)),
                    _ => assert_eq!(a, b),
                }
            }
        }
    }
    // Until a figure is known a dash stands in its place.
    let hud = Hud { counter: Some((Level::Details, Rates::default())), ..hud(Corner::TopLeft, None, &[]) };
    let (unknown, shapes) = laid(&hud, P1080, 1.0);
    assert_eq!(unknown.size, shapes_at(60.0, Level::Details).0.size);
    assert_eq!(shapes.iter().filter(|s| matches!(s, Shape::Text { text, .. } if text == "-")).count(), 3);
}

#[test]
fn the_levels_show_what_they_say() {
    let texts = |level| {
        let (_, shapes) = laid(&hud(Corner::TopLeft, Some(level), &[]), P1080, 1.0);
        shapes.into_iter().filter_map(|s| if let Shape::Text { text, .. } = s { Some(text.into_owned()) } else { None }).collect::<Vec<_>>()
    };
    assert_eq!(texts(Level::Fps), ["142", "FPS"]);
    assert_eq!(texts(Level::Details), ["142", "FPS", "7.0", "ms", "114", "1% low"]);
}

#[test]
fn notices_stand_beside_the_counter_and_never_on_it() {
    let notices = [Notice::Compiling { left: 1284, of: 2038 }, Notice::Recording { seconds: 42 }];
    for output in [P1080, (3440, 1440), (1280, 720)] {
        for corner in Corner::ALL {
            let (laid, shapes) = laid(&hud(corner, Some(Level::Details), &notices), output, 1.0);
            let all = plates(&laid, &shapes);
            assert_eq!(all.len(), 3);
            // The counter is the one nearest the corner, the rest follow in order.
            let from_edge = |(_, y, _, h): (f32, f32, f32, f32)| if corner.bottom() { output.1 as f32 - y - h } else { y };
            assert_eq!(from_edge(all[0]), margin(output, 1.0) as f32);
            assert!(from_edge(all[0]) < from_edge(all[1]) && from_edge(all[1]) < from_edge(all[2]));
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    let apart = a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
                    assert!(apart, "{corner:?}: {a:?} and {b:?}");
                }
                // Each on the corner's own side.
                let side = if corner.right() { output.0 as f32 - a.0 - a.2 } else { a.0 };
                assert_eq!(side, margin(output, 1.0) as f32);
            }
        }
    }
    // Without the counter the notice has the corner.
    let (laid, shapes) = laid(&hud(Corner::BottomRight, None, &notices[..1]), P1080, 1.0);
    let (x, y, w, h) = plates(&laid, &shapes)[0];
    assert_eq!((1920.0 - x - w, 1080.0 - y - h), (16.0, 16.0));
}

#[test]
fn notices_stand_after_the_detailed_panel_or_beside_it() {
    let notices = [Notice::Ready];
    for corner in Corner::ALL {
        // The panel leaves room along the side.
        let panel = (316, 702);
        let hud = Hud { panel: Some(panel), ..hud(corner, Some(Level::Details), &notices) };
        let (laid, shapes) = laid(&hud, P1080, 1.0);
        let all = plates(&laid, &shapes);
        assert_eq!(all.len(), 1, "the panel is the counter: no small one with it");
        let (x, y, w, h) = all[0];
        let panel_at = place(corner, P1080, panel, 16, (0, 0));
        let clear = y >= (panel_at.1 + panel.1) as f32 || y + h <= panel_at.1 as f32;
        assert!(clear, "{corner:?}: {:?}", all[0]);
        assert!(y >= 0.0 && y + h <= 1080.0);
        assert!(x >= 0.0 && x + w <= 1920.0);
        // A panel as tall as the output lets, and more notices than the room
        // after it holds: they go beside it.
        let panel = (418, 929);
        let many = [Notice::Loading { seconds: 3 }, Notice::Compiling { left: 9, of: 10 }, Notice::Recording { seconds: 1 }, Notice::NotSaved];
        let hud = Hud { panel: Some(panel), notices: &many, ..hud };
        let (laid, shapes) = self::laid(&hud, P1080, 1.0);
        let panel_at = place(corner, P1080, panel, 16, (0, 0));
        let all = plates(&laid, &shapes);
        assert_eq!(all.len(), 4);
        for (x, y, w, h) in all {
            let clear = x >= (panel_at.0 + panel.0) as f32 || x + w <= panel_at.0 as f32;
            assert!(clear, "{corner:?}: beside");
            assert!(y >= 0.0 && y + h <= 1080.0 && x >= 0.0 && x + w <= 1920.0);
        }
    }
}

#[test]
fn a_notices_room_only_grows_while_it_is_up() {
    let mut kept = Kept::default();
    let mut shapes = Vec::new();
    let wide = |left: u64, kept: &mut Kept| {
        let notices = [Notice::Compiling { left, of: 20_000 }];
        build(&hud(Corner::TopLeft, None, &notices), P1080, 1.0, kept, &mut measure, &mut Vec::new()).expect("a notice").size.0
    };
    let long = wide(12_345, &mut kept);
    assert_eq!(wide(12_299, &mut kept), long, "another figure of the same length");
    assert_eq!(wide(999, &mut kept), long, "a shorter one keeps the room");
    assert_eq!(wide(7, &mut kept), long);
    // Gone and back: the room is taken anew.
    assert!(build(&hud(Corner::TopLeft, None, &[]), P1080, 1.0, &mut kept, &mut measure, &mut shapes).is_none());
    assert!(wide(7, &mut kept) < long);
}

#[test]
fn a_long_name_does_not_grow_past_the_widest_plate() {
    let notices = [Notice::Saved("frames-2026-12-28-15-04-11-a-very-long-name-that-goes-on-and-on-and-on-and-on-for-ever.csv".into())];
    let (laid, shapes) = laid(&hud(Corner::TopLeft, None, &notices), P1080, 1.0);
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
    assert_eq!(said(Notice::Compiling { left: 1284, of: 2038 }), "Compiling shaders|1,284 left · 36%");
    assert_eq!(said(Notice::Pipelines { making: 3 }), "Compiling pipelines|3");
    assert_eq!(said(Notice::Ready), "Shaders ready|");
    assert_eq!(said(Notice::Loading { seconds: 3 }), "Loading|3 s");
    assert_eq!(said(Notice::Recording { seconds: 102 }), "Recording frames|1:42");
    assert_eq!(said(Notice::Saved("a.csv".into())), "Frame log saved|a.csv");
    assert_eq!(said(Notice::NotSaved), "Frame log not written: the log says why|");
    assert_eq!(thousands(1_234_567), "1,234,567");
}

#[test]
fn nothing_to_say_is_no_picture() {
    let mut shapes = vec![Shape::Clip(None)];
    assert!(build(&hud(Corner::TopLeft, None, &[]), P1080, 1.0, &mut Kept::default(), &mut measure, &mut shapes).is_none());
    assert!(shapes.is_empty());
    // The detailed panel alone is not ours to draw.
    let hud = Hud { panel: Some((316, 702)), ..hud(Corner::TopLeft, Some(Level::Fps), &[]) };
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
