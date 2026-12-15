use super::*;

#[test]
fn bundled_typefaces_are_the_requested_static_weights() {
    assert_eq!(face(false).name(), Some("Kumbh Sans Medium"));
    assert_eq!(face(true).name(), Some("Kumbh Sans Bold"));
    for c in "VINT 48.5 fps / Préparation".chars() {
        assert!(face(false).has_glyph(c));
    }
}

const GRID: Grid = Grid {
    columns: 24,
    margin: 12,
    scale: 1.0,
    width: 312,
    height: 68,
    centred: false,
    char_width: |c| if c == '中' { 2 } else { 1 },
    traditional_cjk: false,
};

fn span(text: &str, column: u16) -> Text<'_> {
    Text {
        text,
        column,
        bold: false,
        colour: ACCENT,
    }
}

fn mask(text: &str, column: u16, head: bool) -> Vec<u8> {
    let mut out = vec![0; (GRID.width * GRID.height) as usize];
    GRID.paint(
        12..if head { 56 } else { 34 },
        head,
        [span(text, column)].into_iter(),
        |at, _, alpha| out[at] = alpha,
    );
    out
}

#[test]
fn wordmark_colours_stop_at_the_end_of_vint() {
    let mut colours = Vec::new();
    let title = Text {
        bold: true,
        ..span("VINT  Settings", 0)
    };
    GRID.paint(12..46, false, [title].into_iter(), |_, rgb, _| {
        colours.push(rgb)
    });
    assert!(colours.contains(&mocha::PEACH));
    assert!(colours.iter().any(|&[r, g, b]| b > r && g > r));
    assert_eq!(colours.last(), Some(&ACCENT));
}

#[test]
fn natural_labels_tabular_counters_and_anchored_values() {
    let right = |m: Vec<u8>| {
        m.iter()
            .enumerate()
            .filter_map(|(i, a)| (*a > 0).then_some(i % GRID.width as usize))
            .max()
            .unwrap()
    };
    assert!(right(mask("WWW", 0, false)) > right(mask("iii", 0, false)) * 2);
    assert_eq!(
        right(mask("1111/", 0, false)),
        right(mask("4444/", 0, false))
    );
    assert_eq!(right(mask("111/", 20, false)), right(mask("4/", 22, false)));
    assert!(right(mask("4/", 22, false)) >= 295);
}

#[test]
fn fractional_scales_keep_letters_in_their_rows_and_columns() {
    for scale in [0.5, 0.75, 1.0, 1.125, 1.5, 2.0, 4.0] {
        let px = |x: f32| (x * scale).round() as u32;
        let grid = Grid {
            scale,
            width: px(312.0),
            height: px(68.0),
            ..GRID
        };
        let mut seen = [false; 2];
        let mut anti_alias = false;
        let mut count = 0;
        grid.paint(
            12..34,
            false,
            [
                span("Ångström WWWWWW", 0),
                Text {
                    colour: INK,
                    bold: true,
                    ..span("124 / 188", 15)
                },
            ]
            .into_iter(),
            |at, colour, alpha| {
                let (x, y) = (at as u32 % grid.width, at as u32 / grid.width);
                let second = colour == INK;
                seen[usize::from(second)] = true;
                assert!((px(12.)..px(34.)).contains(&y));
                assert!((px(12.)..px(300.)).contains(&x));
                assert_eq!(second, x >= px(192.));
                anti_alias |= alpha > 0 && alpha < 255;
                count += 1;
            },
        );
        assert!(seen.iter().all(|s| *s) && anti_alias && count > 100);
    }
}

#[test]
fn large_headers_and_panel_truncation() {
    let area = |mask: Vec<u8>| mask.iter().map(|&a| u64::from(a)).sum::<u64>();
    assert!(area(mask("44", 0, true)) > 3 * area(mask("44", 0, false)));
    assert_eq!(mask("A", 23, false), mask("AB", 23, false));
    assert_eq!(area(mask("中", 23, false)), 0);
    assert_eq!(area(mask("xx", 24, false)), 0);
}

#[test]
fn fallback_scripts_are_visible() {
    for c in ['中', 'Я'] {
        assert!(!face(false).has_glyph(c));
        assert!(mask(&c.to_string(), 0, false).into_iter().any(|a| a != 0));
    }
    #[cfg(windows)]
    assert!(
        mask("Я", 0, false) != mask("о", 0, false),
        "Cyrillic requires real letters"
    );
}

#[test]
fn repeated_draws_reuse_the_same_masks() {
    let footprints = || {
        CACHE.with_borrow(|cache| {
            cache
                .glyphs
                .iter()
                .map(|(&key, glyph)| (key, glyph.mask.as_ptr()))
                .collect::<HashMap<_, _>>()
        })
    };
    mask("VINT 481", 0, false);
    let old = footprints();
    assert!(!old.is_empty());
    mask("VINT 814", 0, false);
    assert!(old == footprints());
    mask("VINT 481", 0, true);
    assert!(footprints().len() > old.len());
}
